/*
 * BetterYouTubeEmbeds frame script for PhoeCord.
 * Adapted from Vencord's betterYoutubeEmbeds plugin (playerFilter.js and recoverEmbed.js),
 * Copyright (c) 2026 Vendicated and contributors, authors coolelectronics, ImLvna and Ven,
 * SPDX-License-Identifier: GPL-3.0-or-later.
 *
 * Runs in YouTube's and youtube-nocookie.com's /embed/ pages before the page's own scripts,
 * as the body of a function called with `settings` (blockAds, fixBlockedEmbeds).
 */
if (settings.blockAds) {
    const installed = Symbol.for("PhoeCord.BetterYouTubeEmbeds.blockAds");
    if (!window[installed]) {
        window[installed] = true;

        const playerUrl = `${location.origin}/youtubei/v1/player`;
        const resolveUrl = `${location.origin}/youtubei/v1/navigation/resolve_url`;
        const adFields = ["adPlacements", "playerAds", "adSlots"];
        const readText = Response.prototype.text;
        const readJson = Response.prototype.json;

        const matchesEndpoint = (url, endpoint) => url === endpoint || url.startsWith(`${endpoint}?`);
        const isPlayerResponse = url => matchesEndpoint(url, playerUrl) || matchesEndpoint(url, resolveUrl);

        const removeAds = (url, response) => {
            // resolve_url can prefetch the player inside a watch endpoint instead of fetching /player.
            const data = matchesEndpoint(url, resolveUrl)
                ? response?.endpoint?.watchEndpoint?.unserializedPrefetchData?.playerResponse
                : response;
            if (!data || typeof data !== "object") {
                return false;
            }
            let changed = false;
            for (const field of adFields) {
                if (Object.hasOwn(data, field)) {
                    delete data[field];
                    changed = true;
                }
            }
            return changed;
        };

        Response.prototype.text = async function () {
            const text = await readText.call(this);
            if (!isPlayerResponse(this.url)) {
                return text;
            }
            try {
                const data = JSON.parse(text);
                if (removeAds(this.url, data)) {
                    return JSON.stringify(data);
                }
            } catch {
                // Let the player handle errors in the original response.
            }
            return text;
        };

        Response.prototype.json = async function () {
            const data = await readJson.call(this);
            if (isPlayerResponse(this.url)) {
                removeAds(this.url, data);
            }
            return data;
        };
    }
}

if (settings.fixBlockedEmbeds) {
    const recover = () => {
        const embed = window.ytcfg?.get("PLAYER_VARS")?.embedded_player_response;
        if (typeof embed !== "string") {
            return;
        }

        let playability;
        try {
            playability = JSON.parse(embed).previewPlayabilityStatus;
        } catch {
            return;
        }

        const identityDenied = playability?.errorCode === "PLAYABILITY_ERROR_CODE_EMBEDDER_IDENTITY_DENIED";
        if (location.hostname === "www.youtube-nocookie.com") {
            // Avoid infinite reload loops by only reloading if the referrer is the main YouTube site.
            if (identityDenied && document.referrer.startsWith("https://www.youtube.com/")) {
                location.reload();
            }
            return;
        }

        const interstitial = playability?.errorScreen?.playerInterstitialRenderer?.content?.interstitialViewModel;
        const embeddingBlocked =
            playability?.status === "UNPLAYABLE" && interstitial?.description?.content?.includes("feature=emb_err_woyt");
        if (identityDenied || embeddingBlocked) {
            const url = new URL(location.href);
            url.hostname = "www.youtube-nocookie.com";
            location.replace(url);
        }
    };

    // The page's player variables exist only once its own scripts have run.
    if (document.readyState === "loading") {
        document.addEventListener("DOMContentLoaded", recover, { once: true });
    } else {
        recover();
    }
}
