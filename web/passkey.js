// WebAuthn glue: base64url fields from the server become ArrayBuffers for the browser.
const b64 = (buf) => btoa(String.fromCharCode(...new Uint8Array(buf))).replace(/\+/g, '-').replace(/\//g, '_').replace(
  /=+$/, '');
export const unb64 = (s) => Uint8Array.from(atob(s.replace(/-/g, '+').replace(/_/g, '/') + '==='.slice((s.length +
  3) % 4)), (c) => c.charCodeAt(0));
export const supported = () => !!window.PublicKeyCredential;

export async function api(path, body = {}) {
  const r = await fetch(path, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(
    body) });
  return { status: r.status, ok: r.ok, data: await r.json().catch(() => ({})) };
}

function toJSON(c) {
  const r = c.response;
  const response = r.attestationObject
    ? { clientDataJSON: b64(r.clientDataJSON), attestationObject: b64(r.attestationObject), transports:
      r.getTransports?.() ?? [] }
    : { clientDataJSON: b64(r.clientDataJSON), authenticatorData: b64(r.authenticatorData), signature: b64(r.signature),
      userHandle: r.userHandle ? b64(r.userHandle) : null };
  return {
    id: c.id, rawId: b64(c.rawId), type: c.type, authenticatorAttachment: c.authenticatorAttachment ?? null,
    clientExtensionResults: c.getClientExtensionResults?.() ?? {}, response,
  };
}

async function options(path, prep) {
  const o = await api(path);
  if (!o.ok) return { ok: false, status: o.status };
  prep(o.data);
  return { ok: true, data: o.data };
}

export async function login() {
  const o = await options('api/auth/passkey/options', (d) => {
    d.challenge = unb64(d.challenge);
    d.allowCredentials = (d.allowCredentials || []).map((c) => ({ ...c, id: unb64(c.id) }));
  });
  if (!o.ok) return o;
  let cred;
  try { cred = await navigator.credentials.get({ publicKey: o.data }); }
  catch { return { ok: false, cancelled: true }; }
  const r = await api('api/auth/passkey/login', toJSON(cred));
  return { ok: r.ok, status: r.status };
}

export async function register(name) {
  const o = await options('api/auth/passkey/register/options', (d) => {
    d.challenge = unb64(d.challenge);
    d.user.id = unb64(d.user.id);
    d.excludeCredentials = (d.excludeCredentials || []).map((c) => ({ ...c, id: unb64(c.id) }));
  });
  if (!o.ok) return o;
  let cred;
  try { cred = await navigator.credentials.create({ publicKey: o.data }); }
  catch (e) { return { ok: false, cancelled: e.name === 'NotAllowedError', exists: e.name === 'InvalidStateError' }; }
  const r = await api('api/auth/passkey/register', { credential: toJSON(cred), name });
  return { ok: r.ok, status: r.status };
}

export function deviceName() {
  const ua = navigator.userAgent;
  const kind = /Android/.test(ua) ? 'Android' : /iPhone|iPad/.test(ua) ? 'iPhone' : /Linux/.test(ua) ? 'Linux' :
    /Mac/.test(ua) ? 'Mac' : /Windows/.test(ua) ? 'Windows' : 'Browser';
  return `${kind}, ${new Date().toLocaleDateString()}`;
}
