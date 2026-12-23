//! PDSTheme's stylesheet template, word for word: `$name` and `${name}` are filled in by
//! [`super::cssgen::build_css`] the way Python's `string.Template.substitute` does it.
//!
//! Ported from PDSTheme by PrikolProvider (https://github.com/PrikolProvider/PDSTheme),
//! `pds/cssgen.py` (`_CSS`) at commit ef6e60d. PDSTheme is under the MIT licence; its notice is
//! kept in `NOTICE`.
//!
//! Structural selectors are intentionally based on the stable *meaningful* prefixes Discord
//! uses (`sidebarList_`, `members_`, `chatContent_` ...), not the rotating hash suffix, so
//! future client builds keep working.

pub const TEMPLATE: &str = r##"/**
 * @name $name
 * @description $description
 * @author $author
 * @version $version
 */

/* ============================================================================
 *  $name
 *  Generated with PDSTheme — a visual Discord theme studio.
 *  $app_url
 *
 *  Install:
 *    Vesktop  → Settings → Themes → Open Themes Folder → copy this file here.
 *    Vencord  → Settings → Themes → Local Themes → Open Folder.
 *  Then enable the theme in the list.
 * ========================================================================== */


/* ---------------------------------------------------------------------------
 *  1. Design tokens
 *
 *  Discord is built on CSS variables. Overriding the variables below themes
 *  every screen consistently — including screens the editor preview does not
 *  show (settings, profiles, menus, modals, voice and discovery).
 * ------------------------------------------------------------------------ */

:root,
body,
body.theme-dark,
body.theme-light,
.theme-dark,
.theme-light {
$var_lines
}


/* ---------------------------------------------------------------------------
 *  2. Typography
 * ------------------------------------------------------------------------ */

html,
body,
#app-mount,
[class^="appMount_"],
[class*=" appMount_"] {
    font-family: var(--font-primary) !important;
}

body {
    font-size: ${base_size}px;
}

[class^="messageContent_"],
[class*=" messageContent_"],
[class^="markup_"],
[class*=" markup_"],
[class^="slateTextArea_"],
[class*=" slateTextArea_"],
[class^="editor_"],
[class*=" editor_"],
textarea,
input {
    font-family: var(--font-primary) !important;
    letter-spacing: ${spacing}px;
}

[class^="messageContent_"],
[class*=" messageContent_"],
[class^="markup_"],
[class*=" markup_"] {
    font-size: ${message_size}px;
    font-weight: ${weight};
    line-height: 1.48;
}

pre,
code,
[class^="codeBlock_"],
[class*=" codeBlock_"],
[class^="codeLine_"],
[class*=" codeLine_"],
[class^="inlineCode_"],
[class*=" inlineCode_"] {
    font-family: var(--font-code) !important;
}


/* ---------------------------------------------------------------------------
 *  3. Background
 * ------------------------------------------------------------------------ */

$bg_block

/* Let the wallpaper / gradient behind the app show through the shell. */
html,
body,
#app-mount,
#app-mount > div,
[class^="app_"],
[class*=" app_"],
[class^="appAsidePanelWrapper_"],
[class*=" appAsidePanelWrapper_"],
[class^="appMount_"],
[class*=" appMount_"],
[class^="bg_"],
[class*=" bg_"] {
    background-color: transparent !important;
}

#app-mount {
    background: transparent !important;
}


/* ---------------------------------------------------------------------------
 *  4. Structural panels
 *
 *  Direct selectors guarantee panel separation even when Discord adds new
 *  nested wrappers around the same semantic regions.
 * ------------------------------------------------------------------------ */

/* Server rail */
[class^="guilds_"],
[class*=" guilds_"],
nav[class^="guilds"],
nav[class*=" guilds"] {
    background: $rail !important;
    background-color: $rail !important;
    border-right: 1px solid $line_soft !important;
}

/* Channel sidebar, DM list and settings sidebar */
[class^="sidebarList_"],
[class*=" sidebarList_"],
[class^="sidebar_"],
[class*=" sidebar_"],
[class^="privateChannels_"],
[class*=" privateChannels_"] {
    background: $sidebar !important;
    background-color: $sidebar !important;
}

[class^="sidebarList_"],
[class*=" sidebarList_"] {
    border-right: 1px solid $line_soft !important;
}

/* Chat */
[class^="chatContent_"],
[class*=" chatContent_"],
main[class^="chatContent_"] {
    background: $chat !important;
    background-color: $chat !important;
}

/* Chat titlebar */
[class^="subtitleContainer_"],
[class*=" subtitleContainer_"] {
    background: $chat_header !important;
    background-color: $chat_header !important;
    border-bottom: 1px solid $line_soft !important;
}

/* Server name header above the channel list */
[class^="sidebarList_"] [class^="header_"],
[class*=" sidebarList_"] [class^="header_"] {
    background: $server_header !important;
    background-color: $server_header !important;
}

/* Member list */
[class^="members_"],
[class*=" members_"],
[class^="membersWrap_"],
[class*=" membersWrap_"],
.chat_z_gUBg > .container_86es0b,
[class^="chatContent_"] ~ [class^="membersWrap_"] {
    background: $members !important;
    background-color: $members !important;
}

[class^="membersWrap_"],
[class*=" membersWrap_"],
[class^="members_"],
[class*=" members_"] {
    border-left: 1px solid $line_soft !important;
}

/* User panel (bottom of the channel sidebar) */
[class^="panels_"],
[class*=" panels_"] {
    background: $user_panel !important;
    background-color: $user_panel !important;
    border-top: 1px solid $line_soft !important;
    border-radius: calc(var(--pds-radius) * 0.75) !important;
}

/* Message composer */
[class^="channelTextArea_"],
[class*=" channelTextArea_"],
[class^="channelTextArea"],
[class*=" channelTextArea"] {
    background: $composer !important;
    background-color: $composer !important;
    border: 1px solid $line_soft !important;
    border-radius: calc(var(--pds-radius) * 0.80) !important;
}

[class^="form_"],
[class*=" form_"],
[class^="themedBackground_"],
[class*=" themedBackground_"] {
    background: transparent !important;
    background-color: transparent !important;
}

/* Search bars */
[class^="searchBar_"],
[class*=" searchBar_"],
[class^="searchBar"],
[class*=" searchBar"] {
    background: $search !important;
    background-color: $search !important;
    border-radius: calc(var(--pds-radius) * 0.65) !important;
}

/* Titlebar (Vesktop / Discord desktop) */
[class^="titleBar_"],
[class*=" titleBar_"],
[class^="typeWindows_"],
[class*=" typeWindows_"] {
    background: $titlebar !important;
    background-color: $titlebar !important;
    border-bottom: 1px solid $line_soft !important;
}

/* Settings */
[class^="standardSidebarView_"],
[class*=" standardSidebarView_"] {
    background: transparent !important;
}

[class^="sidebarRegion_"],
[class*=" sidebarRegion_"] {
    background: $sidebar !important;
}

[class^="contentRegion_"],
[class*=" contentRegion_"],
[class^="contentRegionScroller_"],
[class*=" contentRegionScroller_"] {
    background: $chat !important;
}

/* Keep inner scrollers and wrappers transparent so panel colours show. */
[class^="sidebarList_"] [class^="scroller_"],
[class*=" sidebarList_"] [class^="scroller_"],
[class^="privateChannels_"] [class^="scroller_"],
[class*=" privateChannels_"] [class^="scroller_"],
[class^="members_"] [class^="scroller_"],
[class*=" members_"] [class^="scroller_"],
[class^="chatContent_"] [class^="scroller_"],
[class*=" chatContent_"] [class^="scroller_"],
[class^="guilds_"] [class^="scroller_"],
[class*=" guilds_"] [class^="scroller_"],
[class^="typing_"],
[class*=" typing_"] {
    background: transparent !important;
    background-color: transparent !important;
}


/* ---------------------------------------------------------------------------
 *  5. Glass
 * ------------------------------------------------------------------------ */

$glass_block


/* ---------------------------------------------------------------------------
 *  6. Shapes
 * ------------------------------------------------------------------------ */

:root,
body,
.theme-dark,
.theme-light {
    --radius-xs: ${radius_xs}px;
    --radius-sm: ${radius_sm}px;
    --radius-md: ${radius_md}px;
    --radius-lg: ${radius_lg}px;
    --radius-xl: ${radius_xl}px;
    --radius-round: 9999px;
}

button,
[class^="button_"],
[class*=" button_"],
[class^="lookFilled_"],
[class*=" lookFilled_"],
[class^="lookOutlined_"],
[class*=" lookOutlined_"],
[class^="barButton_"],
[class*=" barButton_"],
[class^="actionButton_"],
[class*=" actionButton_"] {
    border-radius: var(--pds-radius) !important;
}

[class^="card_"],
[class*=" card_"],
[class^="modal_"],
[class*=" modal_"],
[class^="popout_"],
[class*=" popout_"],
[class^="menu_"],
[class*=" menu_"],
[class^="embedWrapper_"],
[class*=" embedWrapper_"],
[class^="userPopout_"],
[class*=" userPopout_"] {
    border-radius: calc(var(--pds-radius) + 4px) !important;
}

[class^="channelTextArea_"],
[class*=" channelTextArea_"],
[class^="textArea_"],
[class*=" textArea_"],
[class^="searchBar_"],
[class*=" searchBar_"],
[class^="input_"],
[class*=" input_"],
[class^="scrollableContainer_"],
[class*=" scrollableContainer_"] {
    border-radius: calc(var(--pds-radius) * 0.75) !important;
}

[class^="avatar_"],
[class*=" avatar_"],
img[class^="avatar_"],
img[class*=" avatar_"] {
    border-radius: $avatar_radius !important;
}


/* ---------------------------------------------------------------------------
 *  7. Buttons
 * ------------------------------------------------------------------------ */

$button_block


/* ---------------------------------------------------------------------------
 *  8. Messages
 * ------------------------------------------------------------------------ */

$message_block

/* Mentions, replies and links */
[class^="mention_"],
[class*=" mention_"] {
    background-color: var(--mention-background) !important;
    color: var(--mention-foreground) !important;
    border-radius: calc(var(--pds-radius) * 0.45);
}

[class^="mention_"]:hover,
[class*=" mention_"]:hover {
    background-color: $accent_30 !important;
}

[class^="mentioned_"],
[class*=" mentioned_"] {
    background: var(--mention) !important;
    background-color: transparent !important;
}

[class^="replying_"],
[class*=" replying_"] {
    background: var(--reply) !important;
    background-color: transparent !important;
}

[class^="mentioned_"]::before,
[class*=" mentioned_"]::before,
[class^="replying_"]::before,
[class*=" replying_"]::before {
    content: "";
    position: absolute;
    left: 0;
    top: calc(var(--radius-sm) / 2);
    bottom: calc(var(--radius-sm) / 2);
    width: 3px;
    border-radius: 3px;
    background: $accent;
}

a,
[class^="link_"],
[class*=" link_"] {
    color: $accent !important;
}

/* Reactions */
[class^="reaction_"],
[class*=" reaction_"] {
    background-color: var(--reaction-background-default) !important;
    border: 1px solid var(--reaction-border-default) !important;
    border-radius: calc(var(--pds-radius) * 0.60) !important;
}

[class^="reaction_"]:hover,
[class*=" reaction_"]:hover {
    background-color: var(--reaction-background-hover) !important;
    border-color: var(--reaction-border-hover) !important;
}

[class^="reaction_"][class*="reactionMe_"],
[class*=" reaction_"][class*="reactionMe_"] {
    background-color: var(--reaction-background-reacted-default) !important;
    border-color: var(--reaction-border-reacted-default) !important;
}

/* Embeds */
[class^="embedFull_"],
[class*=" embedFull_"],
[class^="embedWrapper_"],
[class*=" embedWrapper_"] {
    background: var(--embed-background) !important;
    border-left: 4px solid $accent !important;
    border-radius: calc(var(--pds-radius) * 0.75) !important;
}

/* Selected / hovered rows in channel and member lists */
[class^="modeSelected_"],
[class*=" modeSelected_"] {
    background-color: var(--pds-selected) !important;
    border-radius: calc(var(--pds-radius) * 0.55) !important;
}

[class^="modeSelected_"] [class^="name_"],
[class*=" modeSelected_"] [class^="name_"],
[class^="modeSelected_"] [class^="channelName_"],
[class*=" modeSelected_"] [class^="channelName_"] {
    color: $accent !important;
}

/* Typing dots and tiny chrome details */
[class^="typingDots_"] span,
[class*=" typingDots_"] span {
    background-color: $muted !important;
}

[class^="newMessagesBar_"],
[class*=" newMessagesBar_"],
[class^="barBase_"],
[class*=" barBase_"] {
    background: $accent !important;
    color: $accent_on !important;
    border-radius: calc(var(--pds-radius) * 0.55) !important;
}

[class^="divider_"],
[class*=" divider_"] {
    border-color: $accent !important;
}

/* Avoid leftover chips behind usernames and headers in some builds. */
[class^="username_"],
[class*=" username_"],
[class^="headerText_"],
[class*=" headerText_"],
[class^="nameTag_"],
[class*=" nameTag_"] {
    background: transparent !important;
    background-color: transparent !important;
}


/* ---------------------------------------------------------------------------
 *  9. Scrollbars
 * ------------------------------------------------------------------------ */

$scroll_block


/* ---------------------------------------------------------------------------
 *  10. Motion
 * ------------------------------------------------------------------------ */

$motion_block


/* ---------------------------------------------------------------------------
 *  11. Menus, modals and popouts
 * ------------------------------------------------------------------------ */

[class^="menu_"],
[class*=" menu_"],
[class^="popout_"],
[class*=" popout_"],
[class^="tooltip_"],
[class*=" tooltip_"],
[class^="modal_"],
[class*=" modal_"] {
    background: var(--background-floating) !important;
    background-color: var(--background-floating) !important;
    border: 1px solid $line !important;
    box-shadow: 0 12px 40px rgba(0, 0, 0, 0.45) !important;
}

[class^="menuItem_"],
[class*=" menuItem_"] {
    color: $text !important;
    border-radius: calc(var(--pds-radius) * 0.45) !important;
}

[class^="menuItem_"]:hover,
[class*=" menuItem_"]:hover,
[class^="menuItem_"]:focus,
[class*=" menuItem_"]:focus {
    background-color: var(--background-modifier-hover) !important;
}

[class^="backdrop_"],
[class*=" backdrop_"] {
    background-color: var(--background-modifier-cover) !important;
}

/* Settings rows, selected tabs and profiles */
[class^="side_"] [class^="item_"],
[class*=" side_"] [class^="item_"] {
    border-radius: calc(var(--pds-radius) * 0.55);
    color: $muted;
    transition: background-color var(--pds-anim) ease, color var(--pds-anim) ease;
}

[class^="side_"] [class^="item_"]:hover,
[class*=" side_"] [class^="item_"]:hover {
    background: $hover;
    color: $text;
}

[class^="side_"] [class^="item_"][class*="selected_"],
[class*=" side_"] [class^="item_"][class*="selected_"] {
    background: var(--pds-selected);
    color: $accent;
}

.user-profile-sidebar {
    background: var(--background-floating) !important;
    border-radius: calc(var(--pds-radius) + 2px) !important;
}

/* Keep text readable on every surface. */
[class^="menu_"] [class^="label_"],
[class*=" menu_"] [class^="label_"],
[class^="menuItem_"],
[class*=" menuItem_"] {
    color: $text !important;
}
"##;
