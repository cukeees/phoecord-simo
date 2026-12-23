# Release notes

`docs/releases/<version>.md` is the short, user-facing summary of a release. `release.yml` puts it at the top of the GitHub release (before "Which file do I download?"), and the Discord bot (`Nanda070/phoecord-bot`) posts it to #changelog as a card (Components V2) when the release is published. Nobody posts a release by hand (owner, 2026-12-15).

Write a few bullets, users' words, no internals:

```markdown
- **Added:** BetterGifPicker: the GIF picker opens straight on your favourites; Back still takes you to the front page. <!-- thanks 779870625938276394 -->
- **Fixed:** MessageLogger on Linux: deleted messages stay red in place. <!-- thanks 541278426347208746 -->
- Both new plugins are off by default: turn them on in PhoeCord's settings, then restart Discord.
```

- Labels: `**Added:**` (shown as **New:** in Discord), `**Changed:**`, `**Fixed:**`, `**Removed:**`; a platform goes in brackets, `**Fixed (Linux):**`.
- A line without a label is a note under the bullets.
- **Thanks:** end a bullet with `<!-- thanks <discord id>, <discord id> -->` for each person who asked for that item or reported its bug. GitHub hides the comment; the card shows `(thanks @user!)` and pings only them. No general mention.
