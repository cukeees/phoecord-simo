//! The content of PhoeCord's overlay (task 2.3.21): one PhoeCord element drawn over the whole
//! client. Pure data: what is on screen at a given moment and what its words are.
//!
//! Three things show there. A **banner** is a plugin's `outside::toast_or_notify`: Discord's own
//! toast, one line at the top of the window, one at a time for [`BANNER_LIFETIME`]. A **toast** is one [`Host::notify`] of a plugin; it stays for
//! [`TOAST_LIFETIME`] from the moment it is first on screen, at most [`VISIBLE_TOASTS`] at a time,
//! the rest wait. A **notice** is PhoeCord's own and stays until the user closes it: so far only
//! "some features are off on this build".
//!
//! `hooks::overlay` writes it on the root view's render and, in an in-process launch, adds each
//! `Host::notify` as a toast; the desktop notification stays.
//!
//! [`Host::notify`]: phoecord_core::Host::notify

use phoecord_i18n::{Args, Localizer};
use phoecord_plugins::outside::ToastKind;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How long a toast stays on screen.
pub const TOAST_LIFETIME: Duration = Duration::from_secs(6);
/// How long a banner stays: the default of Discord's `showToast`.
pub const BANNER_LIFETIME: Duration = Duration::from_secs(3);
/// Toasts on screen at once.
pub const VISIBLE_TOASTS: usize = 3;
/// Toasts kept, visible and waiting; beyond it the oldest waiting one is dropped.
pub const QUEUE_LIMIT: usize = 20;
/// A toast's title is cut to this many characters.
pub const TITLE_CHARS: usize = 100;
/// A toast's body is cut to this many characters.
pub const BODY_CHARS: usize = 300;

/// Names one card, for [`Overlay::dismiss`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CardId(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardKind {
    Notice,
    Toast,
}

/// One box of the overlay, with its words ready to draw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    pub id: CardId,
    pub kind: CardKind,
    pub title: String,
    pub body: String,
    /// Label of the button that closes the card.
    pub dismiss: String,
}

/// Discord's own kind of toast: an icon and one text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Banner {
    pub kind: ToastKind,
    pub text: String,
}

/// What the overlay shows now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OverlayView {
    /// Top to bottom: the notice, then the toasts, oldest first.
    pub cards: Vec<Card>,
    /// The line under the cards when toasts are waiting.
    pub more: Option<String>,
    /// At the top of the window.
    pub banner: Option<Banner>,
}

impl OverlayView {
    /// Nothing to draw: the client's own element is left as it is.
    pub fn is_empty(&self) -> bool {
        self.cards.is_empty() && self.more.is_none() && self.banner.is_none()
    }
}

#[derive(Debug)]
struct Toast {
    id: CardId,
    title: String,
    body: String,
    /// When it leaves; `None` while it waits.
    until: Option<Instant>,
}

#[derive(Clone, Copy, Debug)]
struct FeaturesOff {
    id: CardId,
    count: u32,
    dismissed: bool,
}

/// The overlay's state, one per client.
#[derive(Debug, Default)]
pub struct Overlay {
    toasts: VecDeque<Toast>,
    /// The first is on screen, until its time when it has one; the others wait.
    banners: VecDeque<(Banner, Option<Instant>)>,
    features_off: Option<FeaturesOff>,
    last_id: u64,
}

impl Overlay {
    fn new_id(&mut self) -> CardId {
        self.last_id += 1;
        CardId(self.last_id)
    }

    /// Adds one notification of a plugin. `None` when there is no text at all.
    pub fn toast(&mut self, title: &str, body: &str) -> Option<CardId> {
        let (title, body) = (clean(title, TITLE_CHARS), clean(body, BODY_CHARS));
        if title.is_empty() && body.is_empty() {
            return None;
        }
        let id = self.new_id();
        self.toasts.push_back(Toast {
            id,
            title,
            body,
            until: None,
        });
        if self.toasts.len() > QUEUE_LIMIT {
            // The new toast waits itself, so there is always one to drop.
            if let Some(oldest) = self.toasts.iter().position(|t| t.until.is_none()) {
                self.toasts.remove(oldest);
            }
        }
        Some(id)
    }

    /// Adds a banner; an empty one, or one more than [`QUEUE_LIMIT`], is left out.
    pub fn banner(&mut self, kind: ToastKind, text: &str) {
        let text = clean(text, BODY_CHARS);
        if !text.is_empty() && self.banners.len() < QUEUE_LIMIT {
            self.banners.push_back((Banner { kind, text }, None));
        }
    }

    /// How many features the degradation plan turned off. The same number again changes nothing,
    /// so a closed notice stays closed; zero removes it.
    pub fn set_features_off(&mut self, count: u32) {
        if self.features_off.map_or(0, |n| n.count) == count {
            return;
        }
        self.features_off = (count > 0).then(|| FeaturesOff {
            id: self.new_id(),
            count,
            dismissed: false,
        });
    }

    /// Closes a card. `false` when no card with that id is left.
    pub fn dismiss(&mut self, id: CardId) -> bool {
        if let Some(notice) = &mut self.features_off
            && notice.id == id
            && !notice.dismissed
        {
            notice.dismissed = true;
            return true;
        }
        let before = self.toasts.len();
        self.toasts.retain(|t| t.id != id);
        self.toasts.len() != before
    }

    /// What to draw at `now`. Drops the toasts whose time is over and starts the time of those
    /// that come on screen.
    pub fn view(&mut self, now: Instant, tr: &Localizer) -> OverlayView {
        self.toasts.retain(|t| t.until.is_none_or(|u| u > now));
        self.banners
            .retain(|(_, until)| until.is_none_or(|u| u > now));
        let banner = self.banners.front_mut().map(|(banner, until)| {
            until.get_or_insert(now + BANNER_LIFETIME);
            banner.clone()
        });
        let dismiss = tr.t("overlay-dismiss");
        let mut cards = Vec::new();
        if let Some(notice) = self.features_off.filter(|n| !n.dismissed) {
            cards.push(Card {
                id: notice.id,
                kind: CardKind::Notice,
                title: tr.t("overlay-notice-title"),
                body: counted(tr, "overlay-notice-features-off", notice.count),
                dismiss: dismiss.clone(),
            });
        }
        for toast in self.toasts.iter_mut().take(VISIBLE_TOASTS) {
            toast.until.get_or_insert(now + TOAST_LIFETIME);
            cards.push(Card {
                id: toast.id,
                kind: CardKind::Toast,
                title: toast.title.clone(),
                body: toast.body.clone(),
                dismiss: dismiss.clone(),
            });
        }
        let waiting = self.toasts.len().saturating_sub(VISIBLE_TOASTS) as u32;
        OverlayView {
            cards,
            more: (waiting > 0).then(|| counted(tr, "overlay-more", waiting)),
            banner,
        }
    }

    /// When the picture changes by itself: the first toast on screen that leaves.
    pub fn next_change(&self) -> Option<Instant> {
        let banner = self.banners.front().and_then(|(_, until)| *until);
        self.toasts
            .iter()
            .filter_map(|t| t.until)
            .chain(banner)
            .min()
    }

    /// Whether the window has to be drawn again at `now` for the overlay to be right: a toast
    /// that is due on screen has not been drawn yet (it was added since the last render), or the
    /// time of one on screen is up.
    pub fn wants_render(&self, now: Instant) -> bool {
        self.toasts
            .iter()
            .take(VISIBLE_TOASTS)
            .map(|t| t.until)
            .chain(self.banners.front().map(|(_, until)| *until))
            .any(|until| until.is_none_or(|until| until <= now))
    }
}

/// A message with a `$count`, as a number so that the plural form follows it.
fn counted(tr: &Localizer, key: &str, count: u32) -> String {
    let mut args = Args::new();
    args.set("count", count);
    tr.t_args(key, &args)
}

/// One line of at most `max` characters: runs of spaces and control characters become one space.
fn clean(text: &str, max: usize) -> String {
    let line = text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if line.chars().count() <= max {
        return line;
    }
    let mut cut: String = line.chars().take(max.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests {
    use super::*;

    fn en() -> Localizer {
        Localizer::new("en")
    }

    fn titles(view: &OverlayView) -> Vec<&str> {
        view.cards.iter().map(|c| c.title.as_str()).collect()
    }

    fn secs(s: u64) -> Duration {
        Duration::from_secs(s)
    }

    #[test]
    fn a_new_overlay_draws_nothing() {
        let mut overlay = Overlay::default();
        let view = overlay.view(Instant::now(), &en());
        assert!(view.is_empty());
        assert_eq!(overlay.next_change(), None);
        assert!(!overlay.wants_render(Instant::now()));
    }

    #[test]
    fn a_new_toast_wants_a_render_until_drawn_and_again_when_it_leaves() {
        let mut overlay = Overlay::default();
        let start = Instant::now();
        overlay.toast("Updated", "");
        assert!(overlay.wants_render(start), "added from another thread");
        overlay.view(start, &en());
        assert!(!overlay.wants_render(start + secs(1)), "on screen");
        assert!(
            overlay.wants_render(start + TOAST_LIFETIME),
            "its time is up"
        );
        overlay.view(start + TOAST_LIFETIME, &en());
        assert!(!overlay.wants_render(start + TOAST_LIFETIME));
        // A fourth waits off screen: it wants nothing until one of the three leaves.
        for i in 0..VISIBLE_TOASTS + 1 {
            overlay.toast(&format!("t{i}"), "");
        }
        overlay.view(start, &en());
        assert!(!overlay.wants_render(start + secs(1)));
    }

    #[test]
    fn banners_show_one_after_the_other_for_three_seconds() {
        let mut overlay = Overlay::default();
        let start = Instant::now();
        overlay.banner(ToastKind::Wait, " ");
        assert!(!overlay.wants_render(start), "no text, no banner");
        overlay.banner(ToastKind::Wait, "Uploading");
        overlay.banner(ToastKind::Success, "Added");
        assert!(overlay.wants_render(start));
        let text = |overlay: &mut Overlay, at| overlay.view(at, &en()).banner.map(|b| b.text);
        assert_eq!(text(&mut overlay, start).as_deref(), Some("Uploading"));
        assert!(!overlay.wants_render(start + secs(2)));
        assert_eq!(overlay.next_change(), Some(start + BANNER_LIFETIME));
        let second = start + BANNER_LIFETIME;
        assert!(overlay.wants_render(second));
        assert_eq!(text(&mut overlay, second).as_deref(), Some("Added"));
        assert_eq!(text(&mut overlay, second + BANNER_LIFETIME), None);
        assert_eq!(overlay.next_change(), None);
    }

    #[test]
    fn a_toast_shows_what_the_plugin_sent() {
        let mut overlay = Overlay::default();
        let id = overlay
            .toast("Quest done", "Claim it in the quest tab")
            .unwrap();
        let view = overlay.view(Instant::now(), &en());
        assert_eq!(
            view.cards,
            vec![Card {
                id,
                kind: CardKind::Toast,
                title: "Quest done".into(),
                body: "Claim it in the quest tab".into(),
                dismiss: "Dismiss".into(),
            }]
        );
        assert_eq!(view.more, None);
    }

    #[test]
    fn an_empty_notification_is_not_a_toast() {
        let mut overlay = Overlay::default();
        assert_eq!(overlay.toast("  ", "\n"), None);
        assert!(overlay.view(Instant::now(), &en()).is_empty());
    }

    #[test]
    fn text_is_cut_to_length_and_loses_control_characters() {
        let mut overlay = Overlay::default();
        overlay.toast("a\r\n\tb\u{0}", &"я".repeat(BODY_CHARS + 50));
        let card = overlay.view(Instant::now(), &en()).cards.remove(0);
        assert_eq!(card.title, "a b");
        assert_eq!(card.body.chars().count(), BODY_CHARS);
        assert!(card.body.ends_with('…'));
        // Exactly at the limit nothing is cut.
        overlay = Overlay::default();
        overlay.toast("t", &"я".repeat(BODY_CHARS));
        let card = overlay.view(Instant::now(), &en()).cards.remove(0);
        assert_eq!(card.body, "я".repeat(BODY_CHARS));
    }

    #[test]
    fn a_toast_leaves_after_its_lifetime() {
        let start = Instant::now();
        let mut overlay = Overlay::default();
        overlay.toast("one", "");
        assert_eq!(overlay.view(start, &en()).cards.len(), 1);
        assert_eq!(overlay.next_change(), Some(start + TOAST_LIFETIME));
        let almost = start + TOAST_LIFETIME - Duration::from_millis(1);
        assert_eq!(overlay.view(almost, &en()).cards.len(), 1);
        assert!(overlay.view(start + TOAST_LIFETIME, &en()).is_empty());
        assert_eq!(overlay.next_change(), None);
    }

    #[test]
    fn a_waiting_toast_gets_its_full_lifetime_once_shown() {
        let start = Instant::now();
        let mut overlay = Overlay::default();
        for i in 0..VISIBLE_TOASTS + 2 {
            overlay.toast(&format!("t{i}"), "");
        }
        let first = overlay.view(start, &en());
        assert_eq!(titles(&first), ["t0", "t1", "t2"]);
        assert_eq!(first.more.as_deref(), Some("2 more notifications"));
        // Long after, the first three are gone and the next ones start now.
        let later = start + secs(60);
        let second = overlay.view(later, &en());
        assert_eq!(titles(&second), ["t3", "t4"]);
        assert_eq!(second.more, None);
        assert_eq!(overlay.next_change(), Some(later + TOAST_LIFETIME));
    }

    #[test]
    fn dismissing_a_card_lets_the_next_one_in() {
        let mut overlay = Overlay::default();
        let first = overlay.toast("t0", "").unwrap();
        for i in 1..=VISIBLE_TOASTS {
            overlay.toast(&format!("t{i}"), "");
        }
        assert!(overlay.dismiss(first));
        assert!(!overlay.dismiss(first));
        let view = overlay.view(Instant::now(), &en());
        assert_eq!(titles(&view), ["t1", "t2", "t3"]);
    }

    #[test]
    fn a_flood_drops_the_oldest_waiting_toast_not_a_visible_one() {
        let start = Instant::now();
        let mut overlay = Overlay::default();
        for i in 0..VISIBLE_TOASTS {
            overlay.toast(&format!("seen{i}"), "");
        }
        overlay.view(start, &en());
        for i in 0..QUEUE_LIMIT {
            overlay.toast(&format!("new{i}"), "");
        }
        let view = overlay.view(start, &en());
        assert_eq!(titles(&view), ["seen0", "seen1", "seen2"]);
        assert_eq!(
            view.more,
            Some(format!(
                "{} more notifications",
                QUEUE_LIMIT - VISIBLE_TOASTS
            ))
        );
        // The three oldest waiting ones made room.
        let next = overlay.view(start + TOAST_LIFETIME, &en());
        assert_eq!(titles(&next), ["new3", "new4", "new5"]);
    }

    #[test]
    fn the_features_off_notice_stays_above_the_toasts_until_dismissed() {
        let start = Instant::now();
        let mut overlay = Overlay::default();
        overlay.toast("t", "");
        overlay.set_features_off(2);
        let view = overlay.view(start, &en());
        assert_eq!(titles(&view), ["PhoeCord", "t"]);
        assert_eq!(view.cards[0].kind, CardKind::Notice);
        assert_eq!(
            view.cards[0].body,
            "2 features are off on this Discord build."
        );
        let notice = view.cards[0].id;
        // It does not expire.
        let view = overlay.view(start + secs(3600), &en());
        assert_eq!(titles(&view), ["PhoeCord"]);
        assert_eq!(overlay.next_change(), None);
        assert!(overlay.dismiss(notice));
        // Reporting the same state again does not bring it back; a change does.
        overlay.set_features_off(2);
        assert!(overlay.view(start, &en()).is_empty());
        overlay.set_features_off(1);
        let view = overlay.view(start, &en());
        assert_eq!(
            view.cards[0].body,
            "1 feature is off on this Discord build."
        );
        overlay.set_features_off(0);
        assert!(overlay.view(start, &en()).is_empty());
    }

    #[test]
    fn the_strings_are_translated_with_russian_plurals() {
        let ru = Localizer::new("ru");
        for (count, body) in [
            (1, "На этой сборке Discord отключена 1 функция."),
            (3, "На этой сборке Discord отключены 3 функции."),
            (5, "На этой сборке Discord отключено 5 функций."),
        ] {
            let mut overlay = Overlay::default();
            overlay.set_features_off(count);
            let card = overlay.view(Instant::now(), &ru).cards.remove(0);
            assert_eq!(card.body, body);
            assert_eq!(card.dismiss, "Закрыть");
        }
        let mut overlay = Overlay::default();
        for i in 0..VISIBLE_TOASTS + 1 {
            overlay.toast(&format!("t{i}"), "");
        }
        let view = overlay.view(Instant::now(), &ru);
        assert_eq!(view.more.as_deref(), Some("Ещё 1 уведомление"));
    }
}
