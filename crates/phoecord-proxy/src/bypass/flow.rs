//! The flow service's client (`docs/BYPASS.md`): one line of JSON there, one back, over a pipe
//! whose other end is checked to be the real service. Flow runs as long as the connection is
//! open. Windows only; elsewhere there is no Flow.

use phoecord_bypass::{FLOW_OTHER_TOOL, FlowReply, FlowRequest};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

/// The longest a reply may take: the service checks its files' hashes and starts the driver.
const REPLY: Duration = Duration::from_secs(20);
/// A reply longer than this is not one.
const LONGEST: u64 = 64 * 1024;

/// Why Flow does not run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// There is no service to talk to, or it is not PhoeCord's.
    Gone(String),
    /// It answered no.
    Refused(String),
    /// Somebody else's tool of the same kind runs.
    OtherTool,
}

/// An open connection to the service.
pub struct Client<S> {
    io: BufReader<S>,
}

impl<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin> Client<S> {
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn over(io: S) -> Client<S> {
        Client {
            io: BufReader::new(io),
        }
    }

    async fn ask(&mut self, request: &FlowRequest) -> Result<FlowReply, Failure> {
        let gone = |e: std::io::Error| Failure::Gone(e.to_string());
        let talk = async {
            let mut line = serde_json::to_vec(request).map_err(|e| gone(e.into()))?;
            line.push(b'\n');
            self.io.write_all(&line).await.map_err(gone)?;
            self.io.flush().await.map_err(gone)?;
            let mut line = String::new();
            let mut limited = (&mut self.io).take(LONGEST);
            if limited.read_line(&mut line).await.map_err(gone)? == 0 || !line.ends_with('\n') {
                return Err(Failure::Gone("the service hung up".into()));
            }
            serde_json::from_str(&line).map_err(|e| gone(e.into()))
        };
        tokio::time::timeout(REPLY, talk)
            .await
            .unwrap_or_else(|_| Err(Failure::Gone("the service does not answer".into())))
    }

    /// Runs `strategy`, in place of the one before.
    pub async fn start(&mut self, strategy: &str) -> Result<(), Failure> {
        let request = FlowRequest::Start {
            strategy: strategy.into(),
        };
        let reply = self.ask(&request).await?;
        let error = reply.error.unwrap_or_default();
        if reply.ok && reply.running.as_deref() == Some(strategy) {
            Ok(())
        } else if error.starts_with(FLOW_OTHER_TOOL) {
            Err(Failure::OtherTool)
        } else {
            Err(Failure::Refused(error))
        }
    }

    /// The strategies installed, in the order to try them.
    pub async fn strategies(&mut self) -> Result<Vec<String>, Failure> {
        Ok(self.ask(&FlowRequest::Status).await?.strategies)
    }

    /// Whether `strategy` still runs.
    pub async fn runs(&mut self, strategy: &str) -> bool {
        matches!(
            self.ask(&FlowRequest::Status).await,
            Ok(FlowReply { running: Some(name), .. }) if name == strategy
        )
    }
}

#[cfg(windows)]
pub type Pipe = tokio::net::windows::named_pipe::NamedPipeClient;
#[cfg(not(windows))]
pub type Pipe = tokio::io::DuplexStream;

/// Connects to the service, starting it first if it does not run.
#[cfg(windows)]
pub async fn connect() -> Result<Client<Pipe>, Failure> {
    use super::win;
    use phoecord_bypass::{PIPE, SERVICE};
    use tokio::net::windows::named_pipe::ClientOptions;
    let gone = |e: std::io::Error| Failure::Gone(e.to_string());

    // The pipe appears a moment after the service starts, and may be busy with another PhoeCord.
    let mut last = None;
    for _ in 0..50 {
        // Also in the middle: it may have been ending when this began.
        if win::service_process(SERVICE).map_err(gone)? == 0 {
            win::start_service(SERVICE).map_err(gone)?;
        }
        // The default lets the server ask who we are and never act as us.
        match ClientOptions::new().open(PIPE) {
            Ok(pipe) => {
                return match win::is_the_service(&pipe, SERVICE) {
                    Ok(true) => Ok(Client::over(pipe)),
                    Ok(false) => Err(Failure::Gone("the pipe is not the service's".into())),
                    Err(e) => Err(gone(e)),
                };
            }
            Err(e) => last = Some(e),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(gone(last.expect("tried")))
}

#[cfg(not(windows))]
pub async fn connect() -> Result<Client<Pipe>, Failure> {
    Err(Failure::Gone("Windows only".into()))
}

/// Programs that do Flow's work already, by their file names.
#[cfg_attr(not(windows), allow(dead_code))]
const OTHER_TOOLS: &[&str] = &["winws.exe", "winws2.exe", "goodbyedpi.exe"];
/// Games whose anti-cheat may refuse the driver, and FACEIT's own programs.
#[cfg_attr(not(windows), allow(dead_code))]
const GAMES: &[&str] = &[
    "valorant.exe",
    "valorant-win64-shipping.exe",
    "faceit.exe",
    "faceitclient.exe",
];

/// What else runs on this computer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Neighbours {
    pub other_tool: bool,
    pub game: bool,
}

/// Looks at the running programs; takes a few milliseconds.
#[cfg(windows)]
pub fn neighbours() -> Neighbours {
    let Ok(all) = super::win::processes() else {
        return Neighbours::default();
    };
    // PhoeCord's own `winws2.exe` is a child of its service.
    let ours = super::win::service_process(phoecord_bypass::SERVICE).unwrap_or(0);
    judge(all.iter().map(|p| (p.parent, p.name.as_str())), ours)
}

#[cfg(not(windows))]
pub fn neighbours() -> Neighbours {
    Neighbours::default()
}

#[cfg_attr(not(windows), allow(dead_code))]
fn judge<'a>(all: impl Iterator<Item = (u32, &'a str)>, ours: u32) -> Neighbours {
    let mut seen = Neighbours::default();
    for (parent, name) in all {
        seen.other_tool |= OTHER_TOOLS.contains(&name) && (ours == 0 || parent != ours);
        seen.game |= GAMES.contains(&name);
    }
    seen
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn our_own_winws_is_not_another_tool() {
        let ours = [(7, "winws2.exe"), (1, "discord.exe")];
        assert!(!judge(ours.into_iter(), 7).other_tool);
        assert!(judge(ours.into_iter(), 0).other_tool);
        assert!(judge([(8, "goodbyedpi.exe")].into_iter(), 7).other_tool);
        assert!(judge([(8, "valorant.exe")].into_iter(), 7).game);
        assert_eq!(
            judge([(8, "chrome.exe")].into_iter(), 7),
            Neighbours::default()
        );
    }

    #[tokio::test]
    async fn talks_to_the_service() {
        let (ours, theirs) = tokio::io::duplex(1024);
        let service = tokio::spawn(async move {
            let mut io = BufReader::new(theirs);
            let mut asked = Vec::new();
            for reply in [
                r#"{"ok":true,"strategies":["A","B"]}"#,
                r#"{"ok":true,"running":"A"}"#,
                r#"{"ok":true,"running":"A"}"#,
                r#"{"ok":false,"error":"no such strategy"}"#,
                r#"{"ok":false,"error":"other-tool: winws.exe"}"#,
            ] {
                let mut line = String::new();
                io.read_line(&mut line).await.unwrap();
                asked.push(line.trim().to_string());
                io.write_all(format!("{reply}\n").as_bytes()).await.unwrap();
            }
            asked
        });
        let mut c = Client::over(ours);
        assert_eq!(c.strategies().await.unwrap(), ["A", "B"]);
        c.start("A").await.unwrap();
        assert!(c.runs("A").await);
        assert_eq!(
            c.start("Z").await,
            Err(Failure::Refused("no such strategy".into()))
        );
        assert_eq!(c.start("B").await, Err(Failure::OtherTool));
        assert_eq!(
            service.await.unwrap(),
            [
                r#"{"do":"status"}"#,
                r#"{"do":"start","strategy":"A"}"#,
                r#"{"do":"status"}"#,
                r#"{"do":"start","strategy":"Z"}"#,
                r#"{"do":"start","strategy":"B"}"#
            ]
        );
        // It hung up.
        assert!(!c.runs("A").await);
        assert!(matches!(c.start("A").await, Err(Failure::Gone(_))));
    }
}
