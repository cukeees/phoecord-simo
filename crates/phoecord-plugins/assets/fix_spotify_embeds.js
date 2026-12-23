// FixSpotifyEmbeds: Spotify's embeds play very loud, so every audio element gets the volume the
// plugin's `volume` setting names (0 to 100 percent) before it plays.
//
// Adapted from Vencord's FixSpotifyEmbeds (`src/plugins/fixSpotifyEmbeds.desktop/native.ts`,
// GPL-3.0-or-later, Copyright (c) 2023 Vendicated and contributors; author Ven).
//
// Runs in https://open.spotify.com/embed/ pages; `settings` is the host's frozen object.
const percent = Number(settings.volume);
const volume = Math.min(100, Math.max(0, Number.isFinite(percent) ? percent : 10)) / 100;
const original = Audio.prototype.play;
Audio.prototype.play = function () {
  this.volume = volume;
  return original.apply(this, arguments);
};
