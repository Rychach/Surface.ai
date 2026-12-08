// Which shared links can play inside the Community page, and the address of each platform's own
// embed for it. Only single posts and videos have one; profiles, pages, groups and events do not
// (the platforms refuse to be shown inside another site), so those stay links that open outside.
//
// The hosts here must match `frame-src` in the Community page's policy (web_app.rs) and the frame
// allowlist in the Android app (SurfaceWeb.kt). Nothing loads until the rider taps: an embed lets
// that platform see the visit.

const ID = /^[A-Za-z0-9_-]{11}$/;       // a YouTube video
const NUMBER = /^[0-9]{5,25}$/;         // a TikTok video or an X post

export const EMBED_HOSTS = ["www.youtube-nocookie.com", "www.tiktok.com", "platform.twitter.com"];

/** `{ platform, src, shape }` for a link that can be embedded, or `null`. `shape` is "wide", "tall" or "post". */
export function embedFor(link) {
  let url;
  try { url = new URL(String(link || "")); } catch { return null; }
  if (url.protocol !== "https:" || url.username || url.password) return null;
  const host = url.hostname.toLowerCase().replace(/^(www|m|mobile)\./, "");
  const parts = url.pathname.split("/").filter(Boolean);

  if (host === "youtu.be" && ID.test(parts[0] || "")) return youtube(parts[0], "wide");
  if (host === "youtube.com" || host === "music.youtube.com") {
    if (parts[0] === "watch" && ID.test(url.searchParams.get("v") || "")) return youtube(url.searchParams.get("v"), "wide");
    if ((parts[0] === "live" || parts[0] === "embed") && ID.test(parts[1] || "")) return youtube(parts[1], "wide");
    if (parts[0] === "shorts" && ID.test(parts[1] || "")) return youtube(parts[1], "tall");
    return null;
  }
  if (host === "tiktok.com" && (parts[0] || "").startsWith("@") && parts[1] === "video" && NUMBER.test(parts[2] || "")) {
    return { platform: "TikTok", src: `https://www.tiktok.com/embed/v2/${parts[2]}`, shape: "tall" };
  }
  if ((host === "x.com" || host === "twitter.com") && parts[1] === "status" && NUMBER.test(parts[2] || "")) {
    return { platform: "X", src: `https://platform.twitter.com/embed/Tweet.html?id=${parts[2]}&dnt=true`, shape: "post" };
  }
  return null;
}

const youtube = (id, shape) => ({ platform: "YouTube", src: `https://www.youtube-nocookie.com/embed/${id}`, shape });

/** True only for an address this file could have produced; checked again before a frame is made. */
export function isEmbedAddress(src) {
  try { const url = new URL(src); return url.protocol === "https:" && EMBED_HOSTS.includes(url.hostname); } catch { return false; }
}
