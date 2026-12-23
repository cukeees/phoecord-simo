# Phase 2 plugins: plan

Each task is one plugin (or the named rest of one). One task per PR; commit as you go (`docs/AGENTS.md`).

**Done when (every task):** the plugin, or the part named in its row, works on Phoenix as in Vencord, or its row in `docs/PLUGINS.md` says what is left out and why; settings as Vencord's; strings in English and Russian; tests on stand-ins; its locators find their targets on the newest Phoenix Stable (`phoecord sigs`; 2.0.101989 on 2026-12-22); the live check may come after the merge and then stands in the task's row of the README (2.5.1, which collected them, is closed). Same PR: its row in `docs/PLUGINS.md`, a line under "Unreleased" in `docs/CHANGELOG.md`, `docs/CODE_MAP.md` for new files, and its status here.

The texts below are the tasks as they were planned, with what was done added by some owners. **Status, owner and what is left are in the table of [`README.md`](../README.md)**; where a text here says otherwise, the table wins. Not every task has a text here: P.84–P.88, P.95–P.107 and other later ones are described in their table row.

### P.1. PermissionsViewer / ViewIcons (owner: Nanda (Claude session), port from the reference mod (ruling 2026-12-12); v1.0)

**Closed (owner's ruling, 2026-12-13) without the click on group DM icons; it is not ported and not planned.** Was left: the click on group DM icons (to find in RE on 0.1.0.2498: the group DM header icon, `dm-header-avatar` in `ui/dm_header_name.rs`, drawn through GPUI's dynamic dispatch, wants a live look). Done: the banner's click (`hooks::banner`, #505, not checked live); the button beside the client's own role pills (`hooks::role_button` on the roles section's builder, not checked live); the popout's sort-order switch in the user window, saved with the additive `Host::set_setting` (Nanda's review). **Where:** profile. **From:** 2.4.16.

### P.2. MutualGroupDMs (owner: ken; v1.0)

**Done (what was not ported: the table); planned:** a live check (2.5.1); click-to-open (no hook opens a channel) and the group icons (#438) left out. Done: the profile section from the plugin's shared model, under "N Mutual Groups". **Where:** profile. **From:** PLUGINS.md.

### P.3. ShowHiddenThings (owner: ken; v1.0)

**Done (what was not ported: the table); planned:** a live check (2.5.1); the icon in the chat's message header, the invite dialog's banner (not located), Discord's own mod view panel and the discovery filters left out. Done: the timeout mark in the member list and the "Moderator view" profile section, from the plugin's shared model. **Where:** profile, member list. **From:** PLUGINS.md.

### P.4. ImplicitRelationships (owner: ken; v1.0)

**Done (what was not ported: the table); planned:** a live check (2.5.1); the tab inside the Friends page (not located; to find in RE: the Friends page's tab bar and list render) and the avatars (#438) left out. Done: an "Implicit Friends" page in PhoeCord's settings section, listed while the plugin is on (owner ruling 2026-12-09, as Experiments and Sessions in #442). **Where:** Friends page. **From:** PLUGINS.md.

### P.5. BetterFolders (owner: meeeooooowwwwwww; v1.0)

**Removed (owner's ruling, 2026-12-13); nothing is left to do.** What follows is the old text.

**Left:** the live checks (2.5.1): the folder order a drag saves, and a closed pinned DM back in the DM list (PinDMs' own `CHANNEL_CREATE` after `READY`). **Where:** server rail, DM list. **From:** 2.4.24.

### P.6. MessageLinkEmbeds (owner: meeeooooowwwwwww; v1.0)

**Done (what was not ported: the table); planned:** the embed of a linked message in the chat (the data is done). **Where:** message row. **From:** PLUGINS.md.

### P.7. WhoReacted (owner: meeeooooowwwwwww; v1.0)

**Done (what was not ported: the table); planned:** the avatars of who reacted (the data is done). **Where:** message row, reactions. **From:** PLUGINS.md.

### P.8. AntiRickroll (owner: meeeooooowwwwwww; v1.0)

**Done (what was not ported: the table); planned:** the warning under the message and the click dialog (the data is done). **Where:** message row. **From:** PLUGINS.md.

### P.9. ShikiCodeblocks (owner: meeeooooowwwwwww (from matvee, 2026-12-10); v1.0)

**Done (what was not ported: the table); planned:** the live check (2.5.1): the colours in the client's own code block, in its font, and no card under the message. **Where:** message row. **From:** PLUGINS.md.

### P.10. UserMessagesPronouns (owner: meeeooooowwwwwww; v1.0)

**Done (what was not ported: the table); planned:** the pronouns in the message header (today a line under the message). **Where:** message header. **From:** PLUGINS.md.

### P.11. FavoriteEmojiFirst (owner: meeeooooowwwwwww (from matvee, 2026-12-10); v1.0)

**Done (what was not ported: the table); planned:** the live check (2.5.1): the favourites first in the `:` autocomplete, and the account's scores kept after a save. **Where:** emoji picker, autocomplete. **From:** PLUGINS.md.

### P.12. GifProviderSwitcher (owner: buslan (from matvee, 2026-12-10); 1.x)

**Closed (owner, 2026-12-15): the Tenor / GIPHY / Klipy buttons shipped in 1.0.9 (#846) and work.** Was left: the selector in the GIF picker (the provider switch is done). **Where:** GIF picker. **From:** PLUGINS.md.

### P.13. AnonymiseFileNames (owner: Nanda (Claude session), port from the reference mod (ruling 2026-12-12); 1.x (ruling 2026-12-11))

**Done (what was not ported: the table); planned:** the per-file toggle button (the cloud uploads part is done). **Where:** upload. **From:** PLUGINS.md.

### P.14. VoiceMessages (owner: meeeooooowwwwwww; v1.0)

**Done (what was not ported: the table); planned:** recording in the client (`/phoecord voicemessage` is done). **Where:** chat input. **From:** PLUGINS.md.

### P.15. BlurNSFW (owner: jinjer; v1.0)

**Removed (owner's ruling, 2026-12-13); nothing is left to do.** What follows is the old text.

**Left:** a real blur of the picture (today the row is dimmed). **Where:** media. **From:** PLUGINS.md.

### P.16. VoiceDownload (owner: jinjer; 1.x)

**Closed (owner, 2026-12-15): merged (#844, in 1.0.9), checked live, works.** Was left: a button on the voice message player (today a message menu entry). **Where:** media player. **From:** PLUGINS.md.

### P.17. ServerInfo (owner: ctyzc; v1.0)

**Removed (owner's ruling, 2026-12-12):** the plugin is deleted, nothing is left to do. **Where:** menu, window. **From:** PLUGINS.md.

### P.18. FollowUser (owner: ctyzc; v1.0)

**Done (what was not ported: the table); planned:** the user menu entry and the header icon (the data and `/phoecord follow` are done). **Where:** menu, header. **From:** PLUGINS.md.

### P.19. PauseInvitesForever (owner: ctyzc; v1.0)

**Done (what was not ported: the table); planned:** the link in the invite dialog (the data and `/phoecord pauseinvites` are done). **Where:** invite dialog. **From:** PLUGINS.md.

### P.20. BetterRoleContext (owner: ctyzc; v1.0)

**Removed (owner's ruling, 2026-12-13); nothing is left to do.** What follows is the old text.

**Left:** the role menu entries (the code is done; the role menu is not located). **Where:** role menu. **From:** PLUGINS.md.

### P.21. CustomRPC (owner: ctyzc; v1.0)

**Archived (owner's ruling, 2026-12-13); nothing is left to do.** What follows is the old text.

**Left:** the settings page and the preview (the RPC and `/phoecord rpc` are done). **Where:** settings. **From:** PLUGINS.md.

### P.22. Experiments (owner: ctyzc; v1.0)

**Done (what was not ported: the table); planned:** the developer menu and the settings page (the data is done). **Where:** settings. **From:** PLUGINS.md.

### P.23. BetterSessions (owner: ctyzc; v1.0)

**Done (what was not ported: the table); planned:** the names, badge and icons in the sessions list (alerts and `/phoecord sessions` are done). **Where:** settings. **From:** PLUGINS.md.

### P.24. VcNarrator (owner: buslan; v1.0)

**Left:** speech (TTS) and the test button (the notifications are done). **Where:** voice. **From:** PLUGINS.md.

### P.25. CallTimer (owner: buslan; v1.0)

**Done (what was not ported: the table); planned:** the hover card on a voice user (the timer is done). Written (static on 0.1.0.2498): the join times, `hooks::hover_card` and `hooks::voice_user_card` on the row builder; the live run is 2.5.1. **Where:** voice. **From:** PLUGINS.md.

### P.26. AddAttachments (owner: meeeooooowwwwwww (ruling 2026-12-12); 1.x)

**Done (what was not ported: the table); planned:** the live check (2.5.1): a file added to your own message through the menu and the open dialog. **Where:** chat input, message rows, reactions, pickers. **From:** 3.2.1.

### P.27. BetterGifPicker (owner: Nanda, Claude session; 1.x)

**Merged (#861, 1.1.1) and seen live on Stable 2.0.101321 (2026-12-15).** **Done:** `better_gif_picker`, Vencord's port (its one patch, `resultType: null` to `"Favorites"`; no settings): the picker's state keeps its view in one byte (0 front page, 4 favourites), which `GifPicker::new` never stores. The loader detours `new` and sets the byte to 4 in the value it returns when it is 0 (`hooks::gif_picker_start`); the byte's offset and the favourites value come from the render's compare with 4, the constructor is the one single-caller function of `chat/gif_picker.rs` that copies a value a little past that byte (`locate::gif_picker_start`, layout `gif picker start`): found on Stable 2.0.101321 (`new` rva 0x365d0ab, byte +0x48e) and Canary 2.0.101700 (rva 0x34de998, byte +0x4e7). Probed live on Stable by the main session: that one byte opens the picker on favourites, Back goes to the front page. **Left:** a live check of the finished plugin (2.5.1). **Where:** chat input, message rows, reactions, pickers. **From:** 3.2.1.

### P.28. BetterUploadButton (owner: jinjer (ruling 2026-12-15); 1.x)

**Done** (was planned as: everything). **Where:** chat input, message rows, reactions, pickers. **From:** 3.2.1.

### P.29. CharacterCounter (owner: Nanda; 1.x)

**Done** (was planned as: everything). **Where:** chat input, message rows, reactions, pickers. **From:** 3.2.1.

### P.30. CopyEmojiMarkdown (owner: ctyzc; 1.x)

**Done** (was planned as: everything). **Where:** chat input, message rows, reactions, pickers. **From:** 3.2.1.

### P.31. CopyFileContents (owner: ctyzc; 1.x)

**Done** (was planned as: everything). **Where:** chat input, message rows, reactions, pickers. **From:** 3.2.1.

### P.32. DontRoundMyTimestamps (owner: ken; 1.x)

**Done:** `dont_round_my_timestamps`, Vencord's port (moment's `relativeTimeRounding(Math.floor)`): Phoenix's `relativeTime` (`intl/src/relative.rs`) rounds seconds to years with six calls to the runtime's `round`, pointed at its `floor`; the next-change function's `round(x) + 0.5` becomes `floor(x) + 1.0` (`locate::relative_time`, eight patches, all or none); found on 0.1.0.2498 and 0.1.0.2208; stand-in tests.

**Was left:** the live run (2.5.1).

### P.33. GifPaste (owner: Nanda, ported from the reference mod in 2.4.31; 1.x)

**Done** (was planned as: everything). **Where:** chat input, message rows, reactions, pickers. **From:** 3.2.1.

### P.34. GreetStickerPicker (owner: jinjer (ruling 2026-12-15); 1.x)

**Done** (was planned as: everything). **Where:** chat input, message rows, reactions, pickers. **From:** 3.2.1.

### P.35. IrcColors (owner: meeeooooowwwwwww (ruling 2026-12-15); 1.x)

**Done** (was planned as: everything). **Where:** chat input, message rows, reactions, pickers. **From:** 3.2.1.

### P.36. MentionAvatars (owner: meeeooooowwwwwww; 1.x)

**Closed (owner, 2026-12-15): merged in #882, a live check is not required.** Checked live by the developer anyway on Stable 2.0.101652 through the proxy (test account): real avatars before mentions in new and older messages, custom emoji unchanged; the follow-up fixes (the 2.0.101652 locator, the observer) are a PR after #882. Was left: the live check on Stable 2.0.101321 (the avatar before a mention in a message row; a real custom emoji unchanged; a static emoji's picture from the same URL builder). **Where:** message rows (the chat input, reactions and pickers not read). **From:** 3.2.1. **Done:** the run push and custom emoji URL detours (`hooks::mention_avatars`, `locate::mention_avatars`), the avatar hashes (`phoecord_plugins::mention_avatars`); probe and offline read in phoecord-recon `probe/p36-mentions`.

### P.37. NoMaskedUrlPaste (owner: ibryew (ruling 2026-12-15); 1.x)

**Left:** the live check (2.5.1): with the plugin on, select a word in the message box, copy `https://example.com` and press Ctrl+V, then Shift+Insert: the word is replaced by the plain link; with the plugin off Phoenix should make `[word](https://example.com)` (if it does not, the plugin has nothing to do on Phoenix and is closed as such); a plain text paste over a selection and a link paste with nothing selected are unchanged; `loader.log` has `no_masked_url_paste: ... Backspace sent, selection deleted`. **Where:** chat input. **From:** 3.2.1. **Done:** `phoecord_plugins::no_masked_url_paste` (the switch), `hooks::no_masked_url_paste` (paste keys, link test), `line_select::Live::unmask` (Backspace through the client's key dispatch before the paste), `ui::clipboard::read_text`; no new locator: CtrlEnterSend's four hooks and the `text_selection` offsets.

### P.38. NoMiddleClickPaste (owner: ibryew (ruling 2026-12-15); 1.x)

**Left:** the live check (2.5.1) on Linux x86-64, on X11 and on Wayland: select a word somewhere, middle-click the message box: nothing is pasted with the plugin on (`pasteScope = "always"`); with `"focus"`, a middle click into the box that already has the focus pastes and one into a box without it does not; the plugin off pastes as before; `loader.log` has `no_middle_click_paste: App::read_from_primary: read patched to "None"` or `no_middle_click_paste: a middle click pastes only into a field that already had the focus (...)`. Also: whether a bare gpui-base field (`field_primary`) is left with `"focus"` as expected, and whether the locators hold on 2.0.101652 and Canary (not checked: only Stable 2.0.101989 was read). **Where:** chat input, message rows, reactions, pickers. **From:** 3.2.1. **Done:** `phoecord_plugins::no_middle_click_paste` (the switch, `pasteScope`, `blocks`), `phoecord_sigs::locate::middle_paste` (`read_from_primary`, `middle_press`, `X86_NO_PRIMARY`), `hooks::middle_paste` (`plan`, `had_focus`, `disarms`, the System V press entry), `linux::entry::middle_paste`.

### P.39. NoServerEmojis (owner: ibryew (ruling 2026-12-15); 1.x)

**Left:** the live check (typing `:` in a server shows no server emoji, Unicode ones and `@` mentions stay, the section headers and the selection follow the shorter list); `currentServer`, which needs each emoji match's server: a match carries only a section label, and the composer's channel is likely the builder's third argument, which it hands to every search. `phoecord sigs` finds "autocomplete builder" on Windows Stable 2.0.101989 (offline, 2026-12-20). **Where:** chat input, message rows, reactions, pickers. **From:** 3.2.1.

### P.40. NoTypingAnimation (owner: meeeooooowwwwwww (ruling 2026-12-12); 1.x)

**Done (what was not ported: the table); planned:** the live check (2.5.1): still dots in the typing line, with and without TypingTweaks, and on TypingIndicator's channel rows. **Where:** chat input, message rows, reactions, pickers. **From:** 3.2.1.

### P.41. PreviewMessage (owner: ctyzc; 1.x)

**Done** (was planned as: everything). **Where:** chat input, message rows, reactions, pickers. **From:** 3.2.1.

### P.42. QuickMention (owner: meeeooooowwwwwww (ruling 2026-12-12); 1.x)

**Done (what was not ported: the table); planned:** the live check (2.5.1): the mention lands in the message box once the menu has closed. **Where:** chat input, message rows, reactions, pickers. **From:** 3.2.1.

### P.43. RevealAllSpoilers (owner: ctyzc; 1.x)

**Done** (was planned as: everything). **Where:** chat input, message rows, reactions, pickers. **From:** 3.2.1.

### P.44. StickerPaste (owner: jinjer (ruling 2026-12-15); 1.x)

**Done** (was planned as: everything). **Where:** chat input, message rows, reactions, pickers. **From:** 3.2.1.

### P.45. SuperReactionTweaks (owner: meeeooooowwwwwww (ruling 2026-12-15); 1.x)

**Done** (was planned as: everything). **Where:** chat input, message rows, reactions, pickers. **From:** 3.2.1.

### P.46. AlwaysAnimate (owner: main session, Claude, since 2026-12-12; was jinjer; 1.x)

**Done** (was planned as: everything). **Where:** pictures, GIFs, embeds, downloads, links. **From:** 3.2.2.

### P.47. BetterGifAltText (owner: jinjer; 1.x)

**Done** (was planned as: everything). **Where:** pictures, GIFs, embeds, downloads, links. **From:** 3.2.2.

### P.48. BetterYouTubeEmbeds (owner: jinjer; 1.x)

**Done** (was planned as: everything). **Where:** pictures, GIFs, embeds, downloads, links. **From:** 3.2.2.

### P.49. DirectFileDownload (owner: jinjer; 1.x)

**Done** (was planned as: everything). **Where:** pictures, GIFs, embeds, downloads, links. **From:** 3.2.2.

### P.50. FixSpotifyEmbeds (owner: jinjer; 1.x)

**Done** (was planned as: everything). **Where:** pictures, GIFs, embeds, downloads, links. **From:** 3.2.2.

### P.51. HideMedia (owner: jinjer; 1.x)

**Done** (was planned as: everything). **Where:** pictures, GIFs, embeds, downloads, links. **From:** 3.2.2.

### P.52. ImageFilename (owner: jinjer; 1.x)

**Done** (was planned as: everything). **Where:** pictures, GIFs, embeds, downloads, links. **From:** 3.2.2.

### P.53. ImageLink (owner: jinjer; 1.x)

**Done** (was planned as: everything). **Where:** pictures, GIFs, embeds, downloads, links. **From:** 3.2.2.

### P.54. OpenInApp (owner: jinjer; 1.x)

**Removed (owner's ruling, 2026-12-13):** the plugin is deleted, nothing is left to do. (Was: everything.) **Where:** pictures, GIFs, embeds, downloads, links. **From:** 3.2.2.

### P.55. ReplaceGoogleSearch (owner: jinjer; 1.x)

**Done** (was planned as: everything). **Where:** pictures, GIFs, embeds, downloads, links. **From:** 3.2.2.

### P.56. UnlockedAvatarZoom (owner: jinjer; 1.x)

**Done** (was planned as: everything). **Where:** pictures, GIFs, embeds, downloads, links. **From:** 3.2.2.

### P.57. RoleColorEverywhere (owner: matvee; 1.x)

**Done:** the plugin with Vencord's settings; the names model (role colours by member and role, message authors, channel → server); `role_colors` (the lookup the three role-colour plugins share, CSS `color-mix` in OKLab); message text (`colorChatMessages`, through the message-row plan on Phoenix 2.0.101321, mixed into the palette's `text-default`).

**Done on 2.0.101652, seen live (2026-12-16): the member list's role-group headers (`memberList`).** **Left (no locator on 2.0.101321):** mentions, voice channel users, reactors, poll voters. A probe (2026-12-12, private notes) showed the member name builder and the list builder run, but the group-header builder was never seen running; the others are not views and no inner builder is found. An explicit @mention and a poll cannot be observed without posting from the account. The member list names already carry the role colour from the client. **From:** 3.2.3.

### P.58. BetterRoleDot (owner: matvee; 1.x)

**Done (what was not ported: the table); planned:** a live check (2.5.1): the look of the dots row under a profile's roles and its click. Done: the plugin, both settings, the row of role-colour dots under the profile's roles (a click copies the colour); the roles builder's locator got a second route for Stable 2.0.101321 (the toggle's caller's caller, read statically and by a live probe: `(out, ProfileView, ..)` and the section kind on the stack, the user id at `+0x718`), which also puts P.1's shield on that build. Phoenix's own dot takes no click (no hook), and `bothStyles` has no effect on Phoenix (no role dot beside names). **Where:** roles of a profile. **From:** 3.2.3.

### P.59. ColorSighted (owner: matvee; 1.x)

**Done:** `color_sighted`, Vencord's port (status shapes only; Vencord has no settings): the avatar status mark's geometry function (`components/avatar_status.rs`, status in `r8`: 0 online, 1 idle, 2 do not disturb, 3 offline, 4 streaming) made to see every status as online by two patches (`locate::color_sighted`: `mov ebx, r8d` → `xor ebx, ebx`, `test r8b, r8b` → `xor r8d, r8d`), the colours (chosen elsewhere) kept; the member list, other avatars and the Accessibility preview change together; found from a live probe on Stable 2.0.101321; stand-in tests. That function shapes only the animation between two statuses (no visible effect on Stable 2.0.101989): on Windows a third patch, on the function that cuts a mark at rest (`movzx eax, dl` → `xor eax, eax`), is written with them. **Was left:** a live check on Windows; the arm64 function of a mark at rest; Vencord's mobile patch is left out (the phone mark is not drawn by that function).

**Was left:** everything. **Where:** rail, channel and member lists, roles, friends. **From:** 3.2.3.

### P.60. JumpToTop (owner: ctyzc; 1.x)

**Done** (was planned as: everything). **Where:** rail, channel and member lists, roles, friends. **From:** 3.2.3.

### P.61. KeepCurrentChannel (owner: ken; 1.x)

**Done:** nothing to port. Vencord's plugin saves the channel on `CHANNEL_SELECT` and goes back to it after a reload or an account switch; Phoenix keeps its place natively in its local store: the keys `libdiscord.last_selected_guild`, `libdiscord.selected_channels` (per server) and `libdiscord.navigation_history` are in 0.1.0.2498 (static).

**Was left:** the live confirmation (2.5.1): restart the client in a server's channel, then switch servers and come back; if Phoenix does not come back, the plugin is reopened.

### P.62. MutedServersActivityBadge (owner: meeeooooowwwwwww, ruling 2026-12-19; 1.x)

**Done:** `muted_servers_activity_badge`, Vencord's port (the badge of voice, streams, stages and activities, not unread or mention badges). On Stable 2.0.101989 one function sums up a server's activity and returns an empty answer for a muted server; `locate::muted_media` finds it from the mute check the server tooltip uses, and the loader turns the `test al, al` behind that call into `xor al, al`. Stand-in tests and the locator on the installed build.

**Left:** the live comparison with the plugin off (with it on, the voice icon showed on a muted server). **Where:** rail, channel and member lists, roles, friends. **From:** 3.2.3.

### P.63. NoOnboardingDelay (owner: ken; 1.x)

**Done:** `no_onboarding_delay`, Vencord's port: the onboarding page's two 3-second timer awaits (`nav/member/onboarding.rs`, async blocks that then update the page) made zero by two loader patches (`locate::onboarding`: `push 3; pop r8; xor r9d, r9d; call` → `push 0`, the timer helper answers ready for a zero duration); found on 0.1.0.2498 and 0.1.0.2208; stand-in tests.

**Was left:** the live run (2.5.1). **Where:** rail, channel and member lists, roles, friends. **From:** 3.2.3.

### P.64. NoSystemBadge (owner: meeeooooowwwwwww (ruling 2026-12-15); 1.x)

**Done** (was planned as: everything). **Where:** rail, channel and member lists, roles, friends. **From:** 3.2.3.

### P.65. OnePingPerDM (owner: ctyzc; 1.x)

**Done** (was planned as: everything). **Where:** rail, channel and member lists, roles, friends. **From:** 3.2.3.

### P.66. PermissionFreeWill (owner: ctyzc; 1.x)

**Done:** `permission_free_will`, Vencord's port as a window: "Edit Permissions" in the channel menu reads `GET /channels/{id}`, `GET /guilds/{id}` and your member, lists @everyone, the roles (highest first) and the members with an overwrite, and edits each permission (inherit, allow, deny); `PUT`/`DELETE /channels/{id}/permissions/{overwrite}` with no checks; the settings `lockout` and `onboarding` (on by default, as Vencord's) turned off hold a risky save once with the client's warning. Stand-in tests.

**Was left:** the live run (2.5.1); the bypass inside the client's own permission editor (to find in RE: the editor's lockout and onboarding checks). **Where:** rail, channel and member lists, roles, friends. **From:** 3.2.3.

### P.67. PlainFolderIcon (owner: matvee (fix on 2.0.x, owner Nanda 2026-12-14; built by meeeooooowwwwwww, ruling 2026-12-12); 1.x)

**Done:** `plain_folder_icon`: sigs' `folder_icon::checked` (the folder grid ported from the reference mod, checked for Win64's ten or twelve arguments) is `Targets.folder_grid`, with `BlobMask::layer`, `ImageSource::from(&str)` and the client's drop of a layer's `ImageSource` (`drop_source`, read from `layer`'s unwind funclets on Windows x64). The grid returns a finished element, not the `BlobMask` it builds inside (it hands the mask to the element builders, with the badge), so the first version, which called the grid with a server count of 0 and pushed a layer onto its return slot, wrote into memory that was no mask and crashed Discord 2.0.101321 at start (0xC0000409, #727). `hooks::plain_folder_icon` now detours the grid only to mark its thread as inside it, and `BlobMask::layer`: inside the grid the first server's layer is dropped and one image layer of `icons/Folder.svg`, 24 px in the middle of the 48 px folder, is pushed in its place; the other servers' layers are dropped and not pushed. Found on 0.1.0.2498 and Stable 2.0.101321 (`real_builds`), not on 0.1.0.2208. The 2.0.x off guard is removed. Stand-in tests.

**Update 2026-12-16:** the picture was almost black on a dark theme (an image layer has no tint), so a closed folder is now drawn with the folder renderer's own glyph builder (`FolderGrid::glyph`, found structurally on 0.1.0.2498, 2.0.101321 and 2.0.101652), in the folder's colour; the grid is entered through a stub that keeps the renderer's frame, which is checked, and a panic trips the breaker for good. The picture swap (with the icon resolver hooked, as servers without an icon never push a layer) stays as the fallback, and `PHOECORD_PLAIN_FOLDER_PICTURE` forces it for diagnosis. **Checked live on 2.0.101652 (2026-12-16):** a closed folder of two servers shows the open folder's blue glyph, opening and closing it twice does not crash.

**Left:** nothing known. **Where:** rail, channel and member lists, roles, friends. **From:** 3.2.3.

### P.68. SortFriendRequests (owner: ctyzc; 1.x)

**Done** (was planned as: everything). **Where:** rail, channel and member lists, roles, friends. **From:** 3.2.3.

### P.69. AccountPanelServerProfile (owner: meeeooooowwwwwww (ruling 2026-12-19); 1.x)

**Done:** `account_panel_server_profile`, Vencord's port: a right click on the account panel's avatar and name opens your profile popout for the open server (`locate::profile_popout`, `hooks::account_profile`), `prioritizeServerProfile` for the left click; stand-in tests; `sigs` finds the opener on Windows Stable 2.0.101989.

**Left:** the live run; the opener on 2.0.101321 (a wider argument block) and 0.1.0.2498; Vencord's menu with the two "View … Profile" entries. **Where:** account panel, profiles. **From:** 3.2.4.

### P.70. BetterActivities (owner: ken; 1.x)

**Done:** `better_activities`, the userplugin's port (Equicord `betterActivities`): a shared `Activities` model from the presences (as PlatformIndicators collects them; your own from your sessions), in the loader's observer; the member list's marks row (`hooks/name_icons.rs`) starts with an icon per activity (the userplugin's picture rules, the client's image element, `iconSize` 10 to 20 px, Twitch and default glyphs); the profile's "Activities" section lists every activity but the custom status (`userPopout`); application icons for games without assets through `GET /applications/{id}/rpc` on a timer, two at a time, only where the host has network (in-process).

**Was left:** the live run (2.5.1); `removeGameActivityStatus` (hook on the client's own activity line), tooltips on the icons, the carousel style.

### P.71. SecretRingToneEnabler (owner: Nanda, taken over from buslan 2026-12-22; 1.x)

**Done:** `secret_ring_tone_enabler`, Vencord's port (`onlySnow`): the detour on the sender of the client's sound commands (P.103, `hooks::sounds`) puts a secret tone's name in the call tone's command; only on a build that bundles both tones.

**Left:** the live check. **Where:** voice, calls, sounds. **From:** 3.2.5.

### P.72. SoundboardToVoice (owner: Nanda, taken over from buslan 2026-12-22; 1.x)

**What it is:** the owner's Vencord userplugin [SoundboardToVoice](https://github.com/Nanda070/SoundboardToVoice) (GPL-3.0-or-later): a click on a soundboard sound mixes it into your microphone, so others hear it as your voice, without Nitro or the Use Soundboard permission. On the web client it switches voice to the WebRTC engine, where the microphone is a Web Audio stream it can wrap. Phoenix has no such engine to switch to, so none of that code carries over but its rules (volume, hear it yourself, play while muted, push to talk).

**Judged 2026-12-22 as large, built the same day (static, Windows Stable 2.0.101989 and Canary 2.0.102113), shipped in 1.4.4; not run live.**

**Where the engine runs.** `Discord.exe` starts the voice engine either in its own process, by calling `discord_media_core.dll`, or out of it, in `discord_media.exe`. Discord's experiment `2026-11-desktop-oop-media` decides (not enabled: in the client); the client logs "voice engine started in process" or "out of process". PhoeCord is only in the client, so with the engine outside the library never loads here, `loader.log` keeps the line `soundboard_to_voice: waiting for discord_media_core.dll`, and Discord plays the sounds itself.

**The block.** The engine's capture worker takes 10 ms of the microphone at a time, `channels * 480` interleaved `f32` from -1 to 1 at 48 kHz, 1 to 8 channels, and calls one function on it (echo cancelling, noise suppression, gain, voice gate, all in place): `process(out, processor, block, samples, input)`. Its answer has the voice gate (voice activity or push to talk) in one byte, from which the worker takes the speaking state and whether it sends; the input has the mute flag. After the call the worker overwrites a muted block with zeros. `phoecord_sigs::mic_block` finds all of it by structure: the check of the block's size, the only caller, 48000 Hz, the 32768 scale, the mute flag as the one that has the block zeroed, the gate byte as the one that is published. Another shape is a miss: one log line, nothing hooked.

**The mixer.** `hooks::mic_block` runs the engine's function, then `mic_mixer` on the audio thread: preallocated slots (4 sounds, 6 s each), no lock, no allocation. With no sound, a failed, muted or oddly sized block the samples stay byte for byte. The sum is clamped. `soundboard_sound` decodes MP3, Ogg Vorbis and Ogg Opus and resamples to 48 kHz where the click is handled.

**The two processes.** Every Discord 2.0.x launch is a proxy launch: the plugin runs in `phoecord.exe`, the microphone is in the client. With the plugin on at start, the loader waits for the library, puts the detour in and only then subscribes with `mic.sub` (`hooks::mic_feed`); the proxy pushes the decoded sound over that pipe and waits up to 2 s for the answer (`phoecord_proxy::mic_relay`): taken, muted, not in a call, too many sounds. With no subscription the click goes to Discord unchanged. In an in-process launch the plugin is lent the mixer directly.

**The rules.** Muted: nothing is added, playing sounds are dropped, the click says so. Gate open: voice and sound. Gate closed (not speaking, or the push-to-talk key is up): the gate is opened for the sound alone, and the microphone's own samples are left out. `playWhileMuted` is not offered, as the worker zeroes a muted block after the call. A sound waiting over 500 ms for a block (the call ended) is dropped.

**The click.** `POST /channels/{id}/send-soundboard-sound` is answered with 204 by the plugin; to hear the sound yourself the client gets a local `VOICE_CHANNEL_EFFECT_SEND` with your id.

**Left:**

1. The live check, with a second account in the call: `loader.log` says `in the microphone of discord_media_core.dll`; without a click your voice sounds as always; a click is heard by the other account at the right pitch and once by you; voice activity while silent, and push to talk with the key up: the sound is heard, your microphone is not, and the speaking ring goes out after it; muted: nothing is heard; mute in the middle of a sound: it stops and does not come back; leave the call in the middle of a sound and join again: nothing plays.
2. Sounds the client shows as locked send no request; unlocking them is a client hook of its own.
3. The loader in `discord_media.exe`, if Discord turns the experiment on.
4. Linux and macOS.

**Where:** voice, calls, sounds. **From:** 3.2.5.

### P.73. StreamerModeOnStream (owner: ken; 1.x)

**Done:** `streamer_mode_on_stream`, Vencord's port: the gateway's `STREAM_CREATE` / `STREAM_DELETE` whose `stream_key` ends in your id call the additive `Host::set_streamer_mode(on)` (default `Err`, not in the frozen WIT); a refusal is logged once per run; stand-in tests.

**Left:** the switch: find Phoenix 0.1.0.2498's streamer mode toggle in RE (the toggle in the client's settings and the state it writes), implement `Host::set_streamer_mode` in the loader's host, then add the plugin to `OBSERVER_PLUGINS` so the loader's copy switches it behind the proxy; live run in 2.5.1. **Where:** voice, calls, sounds. **From:** 3.2.5.

### P.74. VoiceChatDoubleClick (owner: Nanda, main session; 1.x)

**Done:** `voice_chat_double_click` (off by default; `windowMs` 500, `showHint` false): the locator `locate::voice_join` (the reference mod's, EUPL-1.2) finds the join a sidebar click reaches, the loader's `hooks::voice_join` detours it and joins only on a second click on the same channel inside the window; stand-in tests for the locator and the click logic.

**Was left:** the live run (2.5.1) on Stable and Canary; the hint toast shows only when the loader runs in the client's process. **Where:** voice, calls, sounds. **From:** 3.2.5.

### P.75. BetterSearch (owner: ctyzc; 1.x)

**Done** (was planned as: everything). **Where:** search, settings, the rest. **From:** 3.2.6.

### P.76. BetterSettings (owner: Nanda, Claude session; from ctyzc, 2026-12-13; 1.x)

**Done:** `better_settings` with `disableFade` (the settings layers open and close with no fade; three branch patches found by `locate::settings_fade` and written by `hooks::tweaks`). `organizeMenu` (Windows x64, off by default): the settings cog's menu with a submenu per section; the builder's finishing call goes to `hooks::settings_menu`, which regroups the finished menu with the client's own `Menu` functions (`locate::settings_menu`). Shipped in 1.4.4; `organizeMenu` was seen live on Stable 2.0.101989. **Left:** a live check of `disableFade`; `organizeMenu` on Linux and macOS; `eagerLoad` has nothing to port. **Where:** search, settings, the rest. **From:** 3.2.6.

### P.77. FullSearchContext (owner: ctyzc; 1.x)

**Done:** `full_search_context`, Vencord's port as a window: the results of the last `GET …/messages/search` answer are kept; "Search Results" under Home lists them and gives the picked one Copy Text, Copy Message Link, Copy Message ID, Copy Author ID (Vencord's addition), Copy Channel ID, Pin/Unpin and a confirmed Delete. Stand-in tests.

**Was left:** the live run (2.5.1); the client's own menu on a search result (to find in RE: the search result row's context menu) and the entries that need the client (Reply, Forward, reactions, Mark Unread, Edit). **Where:** search, settings, the rest. **From:** 3.2.6.

### P.78. LoadingQuotes (owner: jinjer (ruling 2026-12-17); 1.x)

**Done:** `loading_quotes`: the locator `loading_tip`, the detour `hooks/loading_tip.rs` and Vencord's settings but for its own quote list and `replaceEvents`. **Left:** the live check; Linux. **Where:** search, settings, the rest. **From:** 3.2.6.

### P.79. oneko (owner: ken; 1.x)

**Done:** `oneko`, Vencord's port: `oneko.js`'s steps as plain data (`ui/oneko.rs`: 10 px a step, 48 px reach, alert, idle sleeping and scratching, the sprite table), drawn by the loader in a layered, click-through popup owned by the client's main window (`oneko_window.rs`; no GPUI element, no signature, no client redraws): every 100 ms toward the cursor as last seen over the client, in logical pixels, scaled by the window's DPI; Vencord's sprite sheet fetched once per run and decoded with `image`; stand-in tests of the steps and the frame cut, loader clippy for Windows (gnu) clean.

**Was left:** the live run (2.5.1).

### P.80. TypingIndicator (owner: buslan; v1.0)

**Done (what was not ported: the table); planned:** the icon or dots in the channel list while someone types (the data and `/phoecord typing` are done); needs a GPUI decoration on the channel row. **Where:** channel list. **From:** 2.4.27 (its source code needs a GPUI layer PhoeCord does not have, so it is written here).

### P.81. MemberCount (owner: Nanda, Claude session, port from the reference mod; 1.x)

**Done (what was not ported: the table); planned:** the live run (2.5.1) of the counts under the server list's tooltip (done 2026-12-13, ported from the reference mod: `hooks/server_tooltip.rs` on the view wrap, the `server_tooltip` locator, `members.get` over the pipe); the member list's counters are not done. **Where:** server rail tooltip, member list. **From:** 2.4.27 (its source code needs a GPUI layer PhoeCord does not have, so it is written here).

### P.82. UserVoiceShow (owner: buslan; v1.0)

**Done (what was not ported: the table); planned:** the voice icon in the DM list and the profile popout (the member list icon is done, 2.4.27). **Where:** DM list, profile popout. **From:** 2.4.27 (its source code needs a GPUI layer PhoeCord does not have, so it is written here).

### P.83. PictureInPicture (owner: jinjer; 1.x)

**Closed (owner, 2026-12-15): merged (#844, in 1.0.9), checked live, works.** Was left: the button on the client's own video and the hand-over of its playback (`VideoPlayer`'s pause and seek); moved from 2.3.18 so it does not hold v1.0 (ruling 2026-12-11). Its RE needs buslan's probes on Stable 2.0.101321 (jinjer has only macOS): the viewer offsets and probe v9 (`phoecord-recon` #14). **Where:** media viewer, video. **From:** 2.3.18.

### P.94. InstantScreenshare (owner: Nanda since 2026-12-22, before: buslan; 1.x)

**Done (step 1, shipped in 1.4.4, not seen live):** `instant_screenshare`, off by default. `locate::go_live` finds the client's own Go Live window, source click and stop; `hooks::go_live` calls them on the UI thread with the main screen's id, from a global hotkey (`hotkey`, default `ctrl+alt+shift+g`) or 2 s after a join (`startOnJoin`, off). The plugin's switch can be listed in the toolbox (`[plugins.toolbox] plugins`). Found on Stable 2.0.101989 and Canary 2.0.102037 and 2.0.102113; 2.0.101652 has another shape, so it stays off there with a line in `loader.log`. Discord must not be minimized: it draws no frame then, and the press is dropped.

**Done (step 2, not seen live):** `autoMute` and `autoDeafen` (1.5.0), and `source` with `sourceName`: a screen by number, the window in front, a window by its title, a camera or capture card by name (`hooks::go_live_source`). The ids are the client's own: `screen-handle:{HMONITOR}`, `window:{HWND}`, `camera:{device id}`; both the client and `discord_media_core.dll` split them at the first colon. A click on a screen or window tile calls the start at once with no process id; a click on a device tile first makes it the source in the window's settings, with the microphone named most like it (`locate::go_live::cameras`, Stable 2.0.101989, Canary 2.0.102037, 2.0.102155 and 2.0.102168). The camera's id is made by the engine, so it is taken from the client's own list, not from Windows.

**Left:** the live check. Not built: `focusDiscord`, Linux and macOS. Port of Equicord's `src/equicordplugins/instantScreenshare` (GPL-3.0). Sound and preview follow the client's own settings. **Where:** voice, Go Live, toolbox. **From:** #feature-request (florence.w_, 2026-12-15).

### P.89. macOS UI (owner: ctyzc (ruling 2026-12-13); 1.x)

**Live check by ctyzc (owner, 2026-12-15); merged in #884.** PhoeCord's on-screen layer on macOS (Apple Silicon): the loader's UI hooks (settings and plugin pages, menus, rows, title bar, windows) found and drawn on the macOS Phoenix build, so the plugins' UI works there as on Windows. Every macOS UI task goes to ctyzc (owner, 2026-12-13). **Done:** merged in #884 (2026-12-15): the arm64 detours and locators, the access gate patch, PhoeCord's styled settings page with text fields and the dismiss stack, the launch through a re-signed copy, AlwaysAnimate, NoAnimations, ShowAllRoles, MoreQuickReactions, FakeNitro's stream quality, StreamerModeOnStream, NoPendingCount, DisableCallIdle and the sound player; PhoeCord.app carries the loader. **Left:** the plugins that still need x86-64-only locators (sidebar rows, some menus and member lists). **Where:** whole client, macOS.

### P.90. ReviewDB (owner: meeeooooowwwwwww (ruling 2026-12-13); 1.x)

**Closed (owner, 2026-12-15): the fixes work.** The fixes after its live check on Stable 2.0.101321 (owner, 2026-12-13). **Where:** profile.

### P.91. CopyUserURLs (owner: meeeooooowwwwwww (ruling 2026-12-13); 1.x)

**Closed (owner, 2026-12-15): the fixes work.** The fixes after its live check on Stable 2.0.101321 (menu entries; diagnostics for where the click stops are in the runbook). **Where:** user menu.

### P.92. macOS Phoenix discovery (owner: ctyzc (ruling 2026-12-13); 1.x)

**Merged (#804, 2026-12-13).** The installer finds Discord Phoenix on macOS (Stable `discord/phoenix-<v>/Discord.app`, Canary `discordcanary/phoenix-<v>/Discord Canary.app`), so the Install tab's Discord build row shows on macOS as on Windows and Linux; checked on Stable 2.0.101321 (Apple Silicon). **Where:** installer, macOS. **From:** 2.4.31.

### P.93. macOS proxy-only launch (owner: ctyzc (maintainer's macOS plan, 2026-12-13); 1.x)

**Merged (#808, 2026-12-13).** `phoecord launch --channel phoenix` on macOS starts Discord's Phoenix through PhoeCord's proxy; the launch stops before Discord starts when PhoeCord's CA is not trusted in the keychain; checked live on Stable 2.0.101321 (Apple Silicon). The loader's UI is P.89. **Where:** launch, macOS. **From:** P.92.
