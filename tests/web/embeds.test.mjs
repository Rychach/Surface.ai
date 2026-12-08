import test from "node:test";
import assert from "node:assert/strict";
import { embedFor, isEmbedAddress, EMBED_HOSTS } from "../../src/web/embeds.js";

test("single videos and posts get their platform's own embed", () => {
  assert.deepEqual(embedFor("https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=10"), { platform: "YouTube", src: "https://www.youtube-nocookie.com/embed/dQw4w9WgXcQ", shape: "wide" });
  assert.equal(embedFor("https://youtu.be/dQw4w9WgXcQ").src, "https://www.youtube-nocookie.com/embed/dQw4w9WgXcQ");
  assert.equal(embedFor("https://m.youtube.com/shorts/dQw4w9WgXcQ").shape, "tall");
  assert.equal(embedFor("https://www.tiktok.com/@rider/video/7301234567890123456").src, "https://www.tiktok.com/embed/v2/7301234567890123456");
  assert.equal(embedFor("https://x.com/rider/status/1700000000000000000").src, "https://platform.twitter.com/embed/Tweet.html?id=1700000000000000000&dnt=true");
  assert.equal(embedFor("https://twitter.com/rider/status/1700000000000000000").platform, "X");
});

test("profiles, pages, events and anything odd stay ordinary links", () => {
  for (const link of [
    "https://www.youtube.com/@somechannel", "https://www.youtube.com/watch?v=short", "https://www.youtube.com/playlist?list=PL123",
    "https://www.tiktok.com/@rider", "https://x.com/rider", "https://www.instagram.com/p/ABCdef12345/", "https://www.facebook.com/events/123456",
    "http://www.youtube.com/watch?v=dQw4w9WgXcQ", "https://user:pw@youtube.com/watch?v=dQw4w9WgXcQ", "https://youtube.com.evil.example/watch?v=dQw4w9WgXcQ",
    "https://evil.example/?https://youtu.be/dQw4w9WgXcQ", "javascript:alert(1)", "", null, "not a link",
  ]) assert.equal(embedFor(link), null, String(link));
});

test("an id can never carry anything into the embed address", () => {
  assert.equal(embedFor("https://youtu.be/dQw4w9WgXc%22"), null);
  assert.equal(embedFor("https://x.com/a/status/12"), null);
  assert.equal(embedFor("https://x.com/a/status/123456?x=%22%3E").src, "https://platform.twitter.com/embed/Tweet.html?id=123456&dnt=true");
  assert.equal(embedFor("https://www.tiktok.com/@a/video/123456789%2F..%2Fx"), null);
});

test("every embed address is on the short list the page policy allows", () => {
  for (const link of ["https://youtu.be/dQw4w9WgXcQ", "https://www.tiktok.com/@r/video/7301234567890123456", "https://x.com/r/status/1700000000000000000"]) {
    const { src } = embedFor(link);
    assert.ok(isEmbedAddress(src), src);
    assert.ok(EMBED_HOSTS.includes(new URL(src).hostname));
  }
  assert.equal(isEmbedAddress("https://www.youtube.com/embed/x"), false);
  assert.equal(isEmbedAddress("https://www.youtube-nocookie.com.evil.example/embed/x"), false);
  assert.equal(isEmbedAddress("http://www.tiktok.com/embed/v2/1"), false);
});
