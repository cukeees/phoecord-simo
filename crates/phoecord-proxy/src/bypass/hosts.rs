//! Which hosts are Discord's, and what each is for. Nothing else is ever touched by the bypass.

use phoecord_bypass::Part;

/// Discord's domains, each with everything under it.
const DOMAINS: &[&str] = &[
    "discord.com",
    "discordapp.com",
    "discord.gg",
    "discordapp.net",
    "discord.media",
    "discordcdn.com",
    "discordactivities.com",
    "discordsays.com",
    "discordpartygames.com",
    "discord-activities.com",
    "discord.app",
    "discord.co",
    "discord.dev",
    "discord.gift",
    "discord.gifts",
    "discord.new",
    "discord.store",
    "dis.gd",
    "discord-attachments-uploads-prd.storage.googleapis.com",
];

/// Where pictures and files come from (`discordapp.net` is all of it).
const MEDIA: &[&str] = &[
    "cdn.discordapp.com",
    "discordcdn.com",
    "discordapp.net",
    "discord-attachments-uploads-prd.storage.googleapis.com",
];

fn under(host: &str, domain: &str) -> bool {
    host.len() >= domain.len() && host.is_char_boundary(host.len() - domain.len()) && {
        let (front, end) = host.split_at(host.len() - domain.len());
        end.eq_ignore_ascii_case(domain) && (front.is_empty() || front.ends_with('.'))
    }
}

/// What a Discord host is for; `None` for every other host.
pub fn part_of(host: &str) -> Option<Part> {
    let host = host.strip_suffix('.').unwrap_or(host);
    if !DOMAINS.iter().any(|d| under(host, d)) {
        return None;
    }
    Some(if MEDIA.iter().any(|d| under(host, d)) {
        Part::Media
    } else if under(host, "discord.gg") {
        Part::Chat
    } else if under(host, "discord.media") {
        Part::Voice
    } else {
        Part::Login
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_discords_own_hosts() {
        for (host, part) in [
            ("discord.com", Part::Login),
            ("Canary.Discord.com", Part::Login),
            ("discord.com.", Part::Login),
            ("gateway.discord.gg", Part::Chat),
            ("gateway-us-east1-b.discord.gg", Part::Chat),
            ("cdn.discordapp.com", Part::Media),
            ("media.discordapp.net", Part::Media),
            ("rotterdam1.discord.media", Part::Voice),
        ] {
            assert_eq!(part_of(host), Some(part), "{host}");
        }
        for host in [
            "",
            "com",
            "notdiscord.com",
            "discord.com.evil.example",
            "youtube.com",
            "127.0.0.1",
            "storage.googleapis.com",
            "дdiscord.com",
        ] {
            assert_eq!(part_of(host), None, "{host}");
        }
    }
}
