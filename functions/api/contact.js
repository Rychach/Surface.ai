// Cloudflare Pages Function: POST /api/contact
// Set CONTACT_WEBHOOK (as a secret) to a Slack or Google Chat incoming webhook URL.
const reply = (status, body) => Response.json(body, { status });
const clean = (v, max) => String(v ?? '').trim().slice(0, max);

export async function onRequestPost({ request, env }) {
  let d;
  try { d = await request.json(); } catch { return reply(400, { error: 'Bad request' }); }
  if (!d || typeof d !== 'object') return reply(400, { error: 'Bad request' });
  if (d.website) return reply(200, { ok: true }); // hidden field: only bots fill it
  const m = { name: clean(d.name, 100), email: clean(d.email, 200), company: clean(d.company, 150), topic: clean(d.topic, 60), message: clean(d.message, 4000) };
  if (!m.name || !m.message || !/^\S+@\S+\.\S+$/.test(m.email)) return reply(422, { error: 'Name, a valid email and a message are needed' });
  if (!env.CONTACT_WEBHOOK) return reply(503, { error: 'Contact is not set up yet' });
  // Escaped so a message cannot trigger mentions or disguised links in the chat tool.
  const text = `New website enquiry\nName: ${m.name}\nEmail: ${m.email}\nCompany: ${m.company || '-'}\nTopic: ${m.topic}\n\n${m.message}`.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
  try {
    const r = await fetch(env.CONTACT_WEBHOOK, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ text }) });
    return r.ok ? reply(200, { ok: true }) : reply(502, { error: 'Could not deliver' });
  } catch { return reply(502, { error: 'Could not deliver' }); }
}
