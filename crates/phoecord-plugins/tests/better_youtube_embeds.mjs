// Offline: node --test crates/phoecord-plugins/tests/better_youtube_embeds.mjs (Node 18+)
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

const script = readFileSync(new URL("../better_youtube_embeds.js", import.meta.url), "utf8");
const install = new Function("window", "location", "Response", "settings", script);
const origin = "https://www.youtube.com";
const player = { videoDetails: { title: "Example" } };
const withAds = { ...player, adPlacements: [1], playerAds: [2], adSlots: [3] };

// Give each frame its own Response prototype without making a request.
function frame(blockAds, host = origin) {
    class FrameResponse extends Response {}
    install({}, { origin: host }, FrameResponse, { blockAds, fixBlockedEmbeds: false });
    return (url, body) => Object.defineProperty(new FrameResponse(body), "url", { value: url });
}

for (const method of ["json", "text"]) {
    const read = async response => method === "json" ? response.json() : JSON.parse(await response.text());

    test(`Response.${method} filters only the prefetched player in resolve_url`, async () => {
        const prefetch = playerResponse => ({
            endpoint: { watchEndpoint: { unserializedPrefetchData: { playerResponse, keep: true } } },
            adSlots: ["outside the player"]
        });
        const body = JSON.stringify(prefetch(withAds));
        for (const host of [origin, "https://www.youtube-nocookie.com"]) {
            const url = `${host}/youtubei/v1/navigation/resolve_url`;
            const response = frame(true, host);
            assert.deepEqual(await read(response(url, body)), prefetch(player));
            assert.deepEqual(await read(response(`${url}?key=test`, body)), prefetch(player));
            assert.deepEqual(await read(response(`${url}_other`, body)), prefetch(withAds));
            assert.deepEqual(await read(response(url, JSON.stringify(withAds))), withAds);
            assert.deepEqual(await read(frame(false, host)(url, body)), prefetch(withAds));
        }
    });

    test(`Response.${method} filters only player responses with blockAds on`, async () => {
        const url = `${origin}/youtubei/v1/player`;
        const body = JSON.stringify(withAds);
        const response = frame(true);
        assert.deepEqual(await read(response(url, body)), player);
        assert.deepEqual(await read(response(`${url}?key=test`, body)), player);
        assert.deepEqual(await read(response(`${url}_other`, body)), withAds);
        assert.deepEqual(await read(frame(false)(url, body)), withAds);
    });
}

test("text preserves malformed and already clean responses byte for byte", async () => {
    const response = frame(true);
    for (const body of ["not JSON", '  { "videoDetails": {} }\n']) {
        assert.equal(await response(`${origin}/youtubei/v1/player`, body).text(), body);
    }
});
