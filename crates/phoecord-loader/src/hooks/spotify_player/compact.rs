//! PhoeCord's own Spotify card (the setting `look = "phoecord"`): the card as it was up to 1.5.2,
//! smaller than Vencord's. The cover, the title and the artists on top, the buttons under them, and
//! the progress bar between the two times. Of what the other look added it has the play icon while
//! the track is paused; the cover, the names and the bar take no clicks.

use super::*;
use crate::ui::call_timer::{padded, plain};

const GAP: f32 = 8.0;
const COVER: f32 = 36.0;
const TITLE_SIZE: f32 = 14.0;
const ARTIST_SIZE: f32 = 12.0;
/// The side of a button's icon.
const BUTTON_ICON: f32 = 18.0;
const BUTTONS_ROW: f32 = 28.0;
const TIMES_ROW: f32 = 14.0;
const ROW_GAP: f32 = 4.0;
/// The card's height: border, padding and the three rows with their gaps.
pub(super) const HEIGHT: f32 = 2.0 + 2.0 * GAP + COVER + BUTTONS_ROW + TIMES_ROW + 2.0 * ROW_GAP;

/// How wide a line of text may be in a panel `panel` pixels wide with a card `margins` narrower.
fn names_width(panel: f32, margins: f32, has_cover: bool) -> f32 {
    let inner = panel - margins - 2.0 - 2.0 * GAP;
    let cover = if has_cover { COVER + GAP } else { 0.0 };
    (inner - cover).max(0.0)
}

/// A button's icon ([`crate::ui::spotify_icons`]) and the client's nearest, which stands in where
/// that is not served. The client's own skip icons say "10" (seconds), so they are not used.
fn icon(action: &'static str, client: &'static str, paused: bool) -> (&'static str, &'static str) {
    match action {
        "toggle" if paused => PLAY,
        _ => (action, client),
    }
}

/// A time as `2:13`, or `1:02:13` from an hour on, in the call timer's fixed pieces.
fn clock(secs: u64) -> Vec<Child> {
    let (hours, minutes, seconds) = (secs / 3600, secs / 60 % 60, secs % 60);
    let pieces = if hours > 0 {
        vec![plain(hours), ":", padded(minutes), ":", padded(seconds)]
    } else {
        vec![plain(minutes), ":", padded(seconds)]
    };
    pieces.into_iter().map(Child::Text).collect()
}

fn card_style(colours: &Colours) -> Style {
    Style {
        gap: Some(ROW_GAP),
        padding: Some(Edges::all(GAP)),
        ..super::card_style(colours, HEIGHT)
    }
}

/// One line of the names: a fixed height and clipped, so it never wraps or widens its column.
fn line_style(size: f32, color: u32) -> Style {
    Style {
        height: Some(Length::Px(size + 4.0)),
        clip: true,
        text_size: Some(size),
        text_color: Some(Hsla::rgb(color, 1.0)),
        ..Style::default()
    }
}

/// The time as its pieces side by side with no gap.
fn time_style() -> Style {
    Style {
        flex: Some(Direction::Row),
        shrink: Some(0.0),
        ..Style::default()
    }
}

impl<M: Memory + Send + Sync + 'static, N: NowPlaying> SpotifyPlayerHook<M, N> {
    /// As [`SpotifyPlayerHook::build_card`], in this look.
    ///
    /// # Safety
    /// As [`StackTop::begin`].
    pub(super) unsafe fn build_compact(
        &self,
        playing: &Playing,
        panel: f32,
    ) -> Result<(Child, Child), String> {
        let b = &self.builders;
        let colours = colours(Look::Phoecord);
        let named = |id: Option<&'static str>, style: Style, children: &[Child]| {
            // SAFETY: the caller's contract.
            match unsafe {
                b.block(&Block {
                    style,
                    children,
                    id: id.map(themed),
                    ..Block::default()
                })
            } {
                Ok(built) if built.styled => Ok(built.element),
                Ok(_) => Err("the style layout is not in this client".into()),
                Err(e) => Err(format!("nothing added: {e:?}")),
            }
        };
        let block = |style: Style, children: &[Child]| named(None, style, children);
        let text = |s: &str| intern(s).map(Child::Text);

        let has_cover = playing.cover.is_some();
        let names_width = names_width(panel, margins(), has_cover);
        let mut lines = Vec::new();
        for (id, line, size, color) in [
            (TITLE_ID, &playing.title, TITLE_SIZE, colours.text),
            (ARTIST_ID, &playing.artists, ARTIST_SIZE, colours.quiet),
        ] {
            let t = text(&ellipsize(line, names_width, size))
                .ok_or_else(|| STRINGS_FULL.to_string())?;
            lines.push(named(Some(id), line_style(size, color), &[t])?);
        }
        let names = block(
            Style {
                flex: Some(Direction::Column),
                grow: Some(1.0),
                min_width: Some(Length::Px(0.0)),
                clip: true,
                ..Style::default()
            },
            &lines,
        )?;

        let mut top = Vec::new();
        if let Some(cover) = &playing.cover
            // SAFETY: the caller's contract.
            && let Some(image) = unsafe { b.image(cover, COVER, COVER) }
        {
            top.push(image);
        }
        top.push(names);
        let top = block(
            Style {
                height: Some(Length::Px(COVER)),
                ..row_style(GAP)
            },
            &top,
        )?;

        let mut rows = vec![top];
        if b.clicks.is_some() {
            let mut buttons = Vec::new();
            for (i, (action, glyph, id, client)) in BUTTONS.iter().enumerate() {
                let (name, client) = icon(action, client, playing.paused);
                let style = Style {
                    padding: Some(Edges::xy(8.0, 4.0)),
                    pointer: true,
                    text_size: Some(16.0),
                    text_color: Some(Hsla::rgb(colours.text, 1.0)),
                    ..Style::default()
                };
                let child = crate::ui::spotify_icons::url(name, colours.icon)
                    // SAFETY: the caller's contract.
                    .and_then(|url| unsafe { b.own_icon(&url, BUTTON_ICON) })
                    // SAFETY: the caller's contract.
                    .or_else(|| unsafe { b.icon(client, BUTTON_ICON, colours.icon) })
                    .unwrap_or(Child::Text(glyph));
                // SAFETY: the caller's contract.
                let built = unsafe {
                    b.block(&Block {
                        style,
                        click: Some(Click {
                            id: themed(id),
                            key: SPOTIFY_KEYS + i,
                        }),
                        children: &[child],
                        ..Block::default()
                    })
                }
                .map_err(|e| format!("nothing added: {e:?}"))?;
                buttons.push(built.element);
            }
            rows.push(named(
                Some(BUTTONS_ID),
                Style {
                    justify: Some(Justify::Center),
                    height: Some(Length::Px(BUTTONS_ROW)),
                    ..row_style(GAP)
                },
                &buttons,
            )?);
        }

        let fill = named(
            Some(PROGRESS_ID),
            bar_style(
                Length::Fraction(filled(playing.position, playing.length, 1.0)),
                colours.fill,
            ),
            &[],
        )?;
        let track = named(
            Some(TRACK_ID),
            Style {
                grow: Some(1.0),
                min_width: Some(Length::Px(0.0)),
                ..bar_style(Length::Auto, colours.track)
            },
            &[fill],
        )?;
        let elapsed = block(time_style(), &clock(playing.position))?;
        let length = block(time_style(), &clock(playing.length))?;
        let bottom = named(
            Some(TIMES_ID),
            Style {
                text_size: Some(11.0),
                text_color: Some(Hsla::rgb(colours.quiet, 1.0)),
                height: Some(Length::Px(TIMES_ROW)),
                ..row_style(GAP)
            },
            &[elapsed, track, length],
        )?;
        rows.push(bottom);
        let card = named(Some(CARD_ID), card_style(&colours), &rows)?;
        let room = block(
            Style {
                height: Some(Length::Px(HEIGHT)),
                shrink: Some(0.0),
                ..Style::default()
            },
            &[],
        )?;
        Ok((card, room))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_is_short_and_the_toggle_shows_what_it_does() {
        let written = |secs| {
            clock(secs)
                .iter()
                .map(|piece| match piece {
                    Child::Text(text) => *text,
                    _ => panic!("no text"),
                })
                .collect::<String>()
        };
        assert_eq!(written(5), "0:05");
        assert_eq!(written(133), "2:13");
        assert_eq!(written(3725), "1:02:05");
        assert_eq!(icon("toggle", "c", false), ("toggle", "c"));
        assert_eq!(icon("toggle", "c", true), PLAY);
        assert_eq!(icon("next", "c", true), ("next", "c"));
    }

    #[test]
    fn the_names_leave_room_for_the_cover() {
        assert_eq!(names_width(359.0, 0.0, false), 341.0);
        assert_eq!(names_width(359.0, 0.0, true), 297.0);
        assert_eq!(names_width(359.0, 1000.0, true), 0.0);
    }
}
