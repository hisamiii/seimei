// Login page: passkey and password authentication.
import { $, svg, ICON, initTheme, passkey } from './core.js';

initTheme(false);
try {
  for (const k of Object.keys(localStorage)) {
    if (k.startsWith('seimei.keep.')) localStorage.removeItem(k);
  }
} catch {}

const err = $('err');
const say = (text) => (err.textContent = text);
$('passkey').prepend(svg(ICON.passkey, 20));
if (!passkey.supported()) $('passkey').hidden = $('or').hidden = true;

$('passkey').addEventListener('click', async () => {
  say('');
  $('passkey').disabled = true;
  const r = await passkey.login().catch(() => ({ ok: false }));
  $('passkey').disabled = false;
  if (r.ok) return location.reload();
  if (r.cancelled) return;
  say(r.status === 409
    ? 'No passkey registered. Sign in with your password.'
    : 'Passkey sign-in failed. Try again or use your password.');
});

$('pwform').addEventListener('submit', async (e) => {
  e.preventDefault();
  say('');
  $('pwbtn').disabled = true;
  const r = await passkey.api('api/auth/password', { password: $('pw').value })
    .catch(() => ({ ok: false, data: {} }));
  $('pwbtn').disabled = false;
  if (r.ok) return location.reload();
  $('pw').select();
  if (r.data?.wait) say(`Too many attempts. Try again in ${r.data.wait}s.`);
  else if (r.status === 401) say('Wrong password. Try again.');
  else say("Couldn't reach the server");
});
