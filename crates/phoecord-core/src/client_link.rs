//! A link to a channel or a message, as [`crate::Host::open_link_in_client`] takes it: read from
//! the forms Discord writes, and written again from its ids alone, so nothing else of what a
//! plugin (or a message it read) put in the link reaches the client.

/// A channel or a message of a server or of the direct messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClientLink {
    /// The server; `None` for a direct message (`@me`).
    pub guild: Option<u64>,
    pub channel: u64,
    pub message: Option<u64>,
}

/// What a link to a place in Discord starts with, before `<server or @me>/<channel>`.
const STARTS: [&str; 5] = [
    "https://discord.com/channels/",
    "https://ptb.discord.com/channels/",
    "https://canary.discord.com/channels/",
    "https://discordapp.com/channels/",
    "discord://-/channels/",
];

/// A Discord id: digits only, no sign, not zero.
fn id(text: &str) -> Option<u64> {
    let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    text.parse().ok().filter(|id| digits && *id != 0)
}

impl ClientLink {
    /// The channel or message `url` names; `None` for any other link. A query, a fragment or a
    /// further path part makes it another link.
    pub fn parse(url: &str) -> Option<ClientLink> {
        let path = STARTS.iter().find_map(|start| url.strip_prefix(start))?;
        let path = path.strip_suffix('/').unwrap_or(path);
        let mut parts = path.split('/');
        let guild = match parts.next()? {
            "@me" => None,
            server => Some(id(server)?),
        };
        let channel = id(parts.next()?)?;
        let message = parts.next().map(id);
        if message == Some(None) || parts.next().is_some() {
            return None;
        }
        Some(ClientLink {
            guild,
            channel,
            message: message.flatten(),
        })
    }

    /// The link as the client's own link handler takes it: `discord://-/channels/…`.
    pub fn app_url(&self) -> String {
        let guild = self.guild.map_or("@me".into(), |g| g.to_string());
        let message = self.message.map_or(String::new(), |m| format!("/{m}"));
        format!("discord://-/channels/{guild}/{}{message}", self.channel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_and_message_links_are_read_and_written_from_their_ids() {
        for (url, app) in [
            (
                "https://discord.com/channels/1/2/3",
                "discord://-/channels/1/2/3",
            ),
            (
                "https://canary.discord.com/channels/1/2",
                "discord://-/channels/1/2",
            ),
            (
                "https://ptb.discord.com/channels/@me/2/3",
                "discord://-/channels/@me/2/3",
            ),
            (
                "https://discordapp.com/channels/@me/2/",
                "discord://-/channels/@me/2",
            ),
            ("discord://-/channels/1/2/3", "discord://-/channels/1/2/3"),
        ] {
            let link = ClientLink::parse(url).unwrap_or_else(|| panic!("{url}"));
            assert_eq!(link.app_url(), app);
            assert_eq!(ClientLink::parse(app), Some(link));
        }
    }

    #[test]
    fn every_other_link_is_refused() {
        for url in [
            "",
            "https://discord.com/channels/",
            "https://discord.com/channels/@me",
            "https://discord.com/channels/1",
            "https://discord.com/channels/1/x",
            "https://discord.com/channels/1/2/3/4",
            "https://discord.com/channels/1/2/x",
            "https://discord.com/channels/1/2//",
            "https://discord.com/channels/1/2?x=1",
            "https://discord.com/channels/1/2/3#x",
            "https://discord.com/channels/1/2 --multi-instance",
            "https://discord.com/channels/+1/2",
            "https://discord.com/channels/0/2",
            "https://discord.com/channels/1/99999999999999999999999",
            "http://discord.com/channels/1/2",
            "https://discord.com.example.com/channels/1/2",
            "https://example.com/channels/1/2",
            "discord://-/invite/abc",
            "discord://-/settings",
        ] {
            assert_eq!(ClientLink::parse(url), None, "{url}");
        }
    }
}
