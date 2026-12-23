# Translate: answers of `/phoecord translate` and `/phoecord autotranslate`.
translate-result = { $text }
    -# Translated from { $language }
translate-auto-on = Auto-translate is **on**: your messages are translated before they are sent.
translate-auto-off = Auto-translate is **off**.
translate-auto-failed-title = Message not translated
translate-bad-language = Unknown language `{ $language }`. Use a code like `de` or a name like `German`.
translate-bad-message = Not a message id or link, or no channel to look in.
translate-no-text = That message has no text to translate.
translate-busy = That message is being translated already.
translate-need-text = Give `text` or `message`.
translate-failed = Could not translate: { $error }
menu-auto-translate = Auto-translate my messages
menu-translate = Translate message
menu-dismiss-translation = Hide translation
window-channel = Target for this channel
window-guild = Target for this server
window-scope-hint = Message translations use channel, then server, then global settings. Enter - to reset an override.

# Settings tab labels (2.4.2)
setting-sent-input = Language of your messages
setting-sent-output = Translate your messages to
setting-received-input = Language of received messages
setting-received-output = Translate received messages to

# The window (2.4.10)
menu-translate-window = Translate Settings
window-title = Translate
window-auto-on = Auto-translate is on: your messages are translated before they are sent.
window-auto-off = Auto-translate is off.
window-hint = Enter a code or English name. Use auto for a source, interface for a target, or a dash for the default. The plugin settings show the same languages. Leave blank to keep the current value.
language-interface = Discord interface language
window-save = Save
window-close = Close
window-not-here = The Translate window needs PhoeCord inside Phoenix; use the settings tab or /phoecord translate instead.
setting-replace-text = Replace the message text with its translation where safe; editing your own message then starts from the translation
setting-quick-translate = Translation button on hover
