// The voice call with Marie, without any page around it. It is shared by the
// Marie page (which draws the call itself) and by /marie/call, a hidden page
// the Ride page frames so the rider can talk to Marie while navigating.
//
// The core talks to Vapi and to the Surface server and reports what happens
// through the `on` callbacks; the page decides how that looks. Nothing here
// touches the DOM.
//
//   const call = createCall({ api, getContext, on, handlers });
//   call.start({ source: "tap" });   call.say("what's my next turn?");   call.end();
//
// `api(path, body)` posts JSON with the rider's token and rejects with an error
// whose `status` is the HTTP status. `getContext()` returns the rider's context
// ({ garage, profile, settings }); the core adds the position and the list of
// device actions this page can answer (`settings.capabilities`).

export const CALL_CHANNEL = "surface-call";
const POLL_MS = 1000;
const CONTEXT_THROTTLE_MS = 15000;
// A device question (nav_status, ...) is answered within this, or Marie is told
// there was no answer: she is waiting out loud, so a slow page must not stall her.
const REQUEST_TIMEOUT_MS = 2000;

// Remembered only while the app stays open (a tab, the installed app, the Mac window).
const greeted = {
  get() { try { return sessionStorage.getItem("marie.greeted") === "1"; } catch { return false; } },
  set() { try { sessionStorage.setItem("marie.greeted", "1"); } catch {} },
};
// A name safe to speak: letters, spaces, hyphens and apostrophes, up to 30 characters.
const cleanName = (text) => (text || "").replace(/[^\p{L}\p{M} '\-]/gu, "").trim().slice(0, 30);

export function createCall({ api, getContext, on = {}, handlers = {} }) {
  // A page's callback throwing must never break the call.
  const emit = (name, ...args) => { try { on[name]?.(...args); } catch {} };
  const mine = (action) => typeof handlers[action] === "function" && Object.hasOwn(handlers, action);

  let state = "idle";
  let vapi = null, session = null, pollTimer = null, polling = false, wakeLock = null, watchId = null;
  let position = null, lastContextSent = 0, speaking = false;
  // Bumped whenever a call ends, so a start that was still connecting can tell it was cancelled.
  let run = 0;

  function setState(next, detail) { state = next; emit("state", next, detail); }
  function setSpeaking(value) {
    if (speaking === value) return;
    speaking = value; emit("speaking", value);
    if (!value && endWhenQuiet) { const attempt = run; setTimeout(() => attempt === run && end(), 300); }
  }
  // Marie asked to end the call ("that's all"): let her finish her sentence, or give up waiting after 4 s.
  let endWhenQuiet = false;
  function endAfterSpeech() {
    if (endWhenQuiet || state !== "live") return;
    endWhenQuiet = true;
    const attempt = run;
    setTimeout(() => attempt === run && end(), 4000);
  }

  // ---- Context: rider, device actions, position -----------------------------
  function buildContext() {
    const context = { ...getContext() };
    context.settings = { ...context.settings, capabilities: Object.keys(handlers).filter(mine) };
    if (position && !context.location) context.location = position;
    return context;
  }
  async function sendContext(force = false) {
    if (!session) return;
    const now = Date.now();
    if (!force && now - lastContextSent < CONTEXT_THROTTLE_MS) return;
    lastContextSent = now;
    try { await api("/api/voice/vapi/context", { surface_session: session, context: buildContext() }); } catch {}
  }
  function startLocation() {
    if (!("geolocation" in navigator) || watchId !== null) return;
    watchId = navigator.geolocation.watchPosition((fix) => {
      const c = fix.coords;
      position = { latitude: c.latitude, longitude: c.longitude, accuracy_m: c.accuracy,
        speed_kmh: c.speed ? c.speed * 3.6 : 0, timestamp_unix: Math.round(fix.timestamp / 1000) };
      sendContext();
    }, () => {}, { enableHighAccuracy: true, maximumAge: 15000, timeout: 20000 });
  }

  // ---- Starting and ending ---------------------------------------------------
  async function start({ source = "tap", firstMessage } = {}) {
    if (state !== "idle") return;
    const attempt = ++run;
    setState("connecting", { source });
    startLocation();
    let opened = null;
    try {
      opened = await api("/api/voice/vapi/session", { context: buildContext() });
      if (!opened.assistant_id || !opened.public_key) throw new Error("The Surface server isn't set up for voice yet.");
      if (attempt !== run) { dropSession(opened.surface_session); return; }   // ended while connecting
      session = opened.surface_session;
      // Loaded now, not with the page: the Ride page frames this module only when the rider asks for Marie.
      const { default: Vapi } = await import("/marie/vapi.js");
      if (attempt !== run) { dropSession(opened.surface_session); session = null; return; }
      const client = new Vapi(opened.public_key);
      vapi = client;
      const current = () => vapi === client;   // events from a call that has been ended are ignored
      client.on("call-start", () => current() && onCallStart(attempt));
      client.on("call-end", () => current() && end(true));
      client.on("speech-start", () => current() && setSpeaking(true));
      client.on("speech-end", () => current() && setSpeaking(false));
      client.on("volume-level", (level) => current() && emit("volume", level));
      client.on("message", (message) => current() && onMessage(message));
      client.on("error", (error) => {
        if (!current()) return;
        const text = error?.error?.message || error?.message || error?.errorMsg || "Voice connection problem.";
        emit("error", typeof text === "string" ? text : "Voice connection problem."); end();
      });
      // The first conversation after opening the app starts with "Hello <name>!";
      // every later one, while the app stays open, with a short "Ready."
      const riderName = cleanName(getContext()?.profile?.preferred_name) || opened.first_name || "there";
      const variableValues = { surface_session: opened.surface_session, rider_memory: opened.rider_memory || "Nothing yet.", rider_name: riderName };
      // Woken by "Hey Marie": she waits for the rider to say what they want instead of greeting,
      // and hangs up sooner if nothing follows (a false wake shouldn't hold the microphone open).
      const overrides = source === "wake"
        ? { firstMessageMode: "assistant-waits-for-user", silenceTimeoutSeconds: 12, variableValues }
        : { firstMessage: typeof firstMessage === "function" ? firstMessage({ riderName, greeted: greeted.get() })
            : firstMessage || (greeted.get() ? "Ready." : `Hello ${riderName}!`), variableValues };
      await client.start(opened.assistant_id, overrides);
      if (attempt !== run) { try { client.stop(); } catch {} return; }
      if (source !== "wake") greeted.set();   // a woken call said no greeting, so the next tap still gets one
    } catch (error) {
      if (attempt !== run) return;   // the rider ended it; whatever failed after that is not news
      const failed = vapi; vapi = null; try { failed?.stop(); } catch {}
      run++; setState("idle", { failed: true });
      if (error?.status === 401) { emit("error", "Please sign in again."); cleanup(); emit("signedOut"); return; }
      emit("error", error?.message || "Couldn't start the conversation.");
      cleanup();
    }
  }
  async function onCallStart(attempt) {
    setState("live");
    sendContext(true);
    try { wakeLock = await navigator.wakeLock?.request("screen"); } catch {}
    if (attempt !== run) { releaseWakeLock(); return; }
    clearInterval(pollTimer);
    pollTimer = setInterval(pollCommands, POLL_MS);
  }
  function onMessage(message) {
    if (!message || typeof message !== "object") return;
    if (message.type === "transcript") {
      if (message.transcript) emit("transcript", { role: message.role, text: message.transcript, final: message.transcriptType === "final" });
    } else if (message.type === "tool-calls") {
      for (const call of message.toolCallList || []) emit("tool", call.function?.name || "");
    }
  }
  function releaseWakeLock() { wakeLock?.release?.()?.catch?.(() => {}); wakeLock = null; }
  function dropSession(id) { if (id) api("/api/voice/vapi/end", { surface_session: id }).catch(() => {}); }
  function cleanup() { if (session) { const id = session; session = null; dropSession(id); } }
  function end(fromVapi = false) {
    run++; endWhenQuiet = false;
    clearInterval(pollTimer); pollTimer = null;
    const finished = vapi; vapi = null;
    if (finished && !fromVapi) { try { finished.stop(); } catch {} }
    releaseWakeLock();
    cleanup();
    setSpeaking(false);
    setState("idle");
  }
  // Say something as the rider, as if they had spoken it (the quick-question chips).
  function say(text) {
    if (state !== "live" || !vapi || !text) return;
    emit("transcript", { role: "user", text, final: true });
    vapi.send({ type: "add-message", message: { role: "user", content: text } });
  }
  // The screen stays on during a call; coming back to the page takes the lock again.
  if (typeof document !== "undefined") {
    document.addEventListener("visibilitychange", async () => {
      if (document.visibilityState === "visible" && state === "live" && !wakeLock) {
        try { wakeLock = await navigator.wakeLock?.request("screen"); } catch {}
      }
    });
  }

  // ---- Commands from Marie ----------------------------------------------------
  async function pollCommands() {
    if (!session || polling) return;
    polling = true;
    try {
      const sid = session;
      const reply = await api("/api/voice/vapi/commands", { surface_session: sid });
      for (const command of reply.commands || []) {
        if (command.request_id) { answerRequest(command, sid); continue; }
        if (command.action === "end_call") { endAfterSpeech(); continue; }
        if (command.action === "listen_for_song") { listenForSong(command.seconds); continue; }
        if (command.action) emit("command", command);
      }
    } catch {} finally { polling = false; }
  }
  // A question Marie asked this device (what's the next turn?). It needs an answer
  // she can use, so every outcome is one: the handler's, "unavailable" or "no_answer".
  async function answerRequest(command, sid) {
    let timer;
    const late = new Promise((resolve) => { timer = setTimeout(() => resolve({ status: "no_answer" }), REQUEST_TIMEOUT_MS); });
    const work = (async () => {
      if (!mine(command.action)) return { status: "unavailable" };
      try { const result = await handlers[command.action](command); return result && typeof result === "object" ? result : { status: "unavailable" }; }
      catch { return { status: "unavailable" }; }
    })();
    const result = await Promise.race([work, late]);
    clearTimeout(timer);
    if (session !== sid) return;   // the call ended while the page was thinking
    api("/api/voice/vapi/reply", { surface_session: sid, request_id: command.request_id, result }).catch(() => {});
  }

  // ---- Music: "what song is this?" ----------------------------------------------
  // Marie asked the app to listen: record a few seconds of what the microphone
  // hears, as it is (no noise removal, which would strip the music), and send it.
  async function listenForSong(seconds) {
    const sid = session;
    if (!sid || listenForSong.busy) return;
    listenForSong.busy = true;
    const giveUp = (message) => api("/api/music/identify", { surface_session: sid, audio_base64: "", mime: "" }).catch(() => {}).finally(() => { if (message) emit("error", message); });
    let stream;
    try {
      stream = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: false, noiseSuppression: false, autoGainControl: false } });
      const mime = ["audio/webm;codecs=opus", "audio/webm", "audio/mp4"].find((type) => window.MediaRecorder?.isTypeSupported?.(type)) || "";
      const recorder = new MediaRecorder(stream, mime ? { mimeType: mime, audioBitsPerSecond: 64000 } : undefined);
      const chunks = [];
      recorder.ondataavailable = (event) => { if (event.data.size) chunks.push(event.data); };
      const stopped = new Promise((resolve) => { recorder.onstop = resolve; });
      emit("listeningToMusic", true);
      recorder.start();
      setTimeout(() => recorder.state !== "inactive" && recorder.stop(), Math.min(Math.max(Number(seconds) || 6, 3), 8) * 1000);
      await stopped;
      const clip = new Blob(chunks, { type: recorder.mimeType || mime || "audio/webm" });
      const bytes = new Uint8Array(await clip.arrayBuffer());
      let binary = ""; for (let index = 0; index < bytes.length; index += 0x8000) binary += String.fromCharCode(...bytes.subarray(index, index + 0x8000));
      await api("/api/music/identify", { surface_session: sid, audio_base64: btoa(binary), mime: clip.type });
    } catch { await giveUp("Couldn't record the music."); }
    finally {
      stream?.getTracks().forEach((track) => track.stop());
      listenForSong.busy = false;
      emit("listeningToMusic", false);
    }
  }

  return {
    start, end: () => end(false), say,
    // Sends the context now (after the rider changes their bike or name).
    refreshContext: () => sendContext(true),
    get state() { return state; },
  };
}

// A call that lives in another document: /marie/call, held by the Surface app
// for Android so it survives a change of page and the screen turning off. The
// page gets the same object as from createCall and drives the call over the
// channel. `ensureHost()` makes sure that document is running and resolves to
// true when it is.
export function connectCall({ on = {}, ensureHost }) {
  const emit = (name, ...args) => { try { on[name]?.(...args); } catch {} };
  let state = "idle", channel = null, ready = false, wantStart = null, attempt = 0;
  const send = (message) => { try { channel?.postMessage({ v: 1, ...message }); } catch {} };
  function setState(next, detail) {
    if (state === next && !detail) return;
    state = next; emit("state", next, detail);
    if (next === "idle") emit("speaking", false);
  }
  function receive(message) {
    if (!message || typeof message !== "object" || message.v !== 1) return;
    switch (message.t) {
      case "state":
        if (!["idle", "connecting", "live"].includes(message.state)) return;
        ready = true;
        // The host answered "idle" to our hello: now it can be asked to start.
        if (wantStart && message.state === "idle") { const source = wantStart; wantStart = null; send({ t: "start", source }); return; }
        wantStart = null; setState(message.state); break;
      case "speaking": emit("speaking", !!message.on); break;
      case "transcript": if (typeof message.text === "string") emit("transcript", { role: message.role, text: message.text, final: !!message.final }); break;
      case "tool": emit("tool", String(message.name || "")); break;
      case "error": if (typeof message.message === "string") emit("error", message.message); break;
      case "signed_out": emit("signedOut"); break;
      case "open_url": emit("command", { action: "open_url", url: message.url }); break;
      case "open_screen": emit("command", { action: "open_screen", screen: message.screen }); break;
    }
  }
  // Open the channel without starting anything, so a call woken by "Hey Marie" shows on this page too.
  function listen() {
    if (channel) return;
    channel = new BroadcastChannel(CALL_CHANNEL);
    channel.onmessage = (event) => receive(event.data);
    send({ t: "hello" });
  }
  async function start({ source = "tap" } = {}) {
    if (state !== "idle") return;
    const mine = ++attempt;
    const failed = () => { if (mine !== attempt) return; wantStart = null; setState("idle", { failed: true }); emit("error", "Marie couldn't start. Try again in a moment."); };
    setState("connecting", { source }); listen();
    let hosted = false;
    try { hosted = await ensureHost(); } catch {}
    if (mine !== attempt) return;
    if (!hosted) return failed();
    ready = false; wantStart = source;
    const asked = Date.now();
    (function ask() {
      if (mine !== attempt || !wantStart) return;
      if (Date.now() - asked > 8000) return failed();
      send({ t: "hello" }); setTimeout(ask, 300);
    })();
  }
  return {
    start, listen,
    end() { attempt++; wantStart = null; send({ t: "end" }); setState("idle"); },
    say(text) { if (state === "live" && text) send({ t: "say", text }); },
    refreshContext() {},
    get state() { return state; },
  };
}
