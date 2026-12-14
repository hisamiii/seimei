# Security model

Only a logged-in browser or a paired phone reaches seimei, and its agents run as the user under their harness's own permissions. In bypass mode the cards limit mistakes, not a determined agent.

## Who can reach seimei

seimei listens on 127.0.0.1 only, and serves only the Host names of its configured origin and localhost. Every route needs a session, except the login routes, `/api/hello` (first-run status, `[server] name` and `[theme]`), the push stream, `/sw.js` and plugin webhooks under `POST /hooks/<plugin>/<target>`.

The service worker is `/sw.js`, and it holds no data. There are two kinds of session:

- **Browsers:** a 30-day `__Host-` cookie after the password or a passkey. The cookie is Lax, HttpOnly and Secure.
- **Phones:** a 12-hour bearer token after the phone signs a challenge with a key in its keystore. The fingerprint unlocks the key for each login. A phone without one uses its screen lock instead, and a device without a screen lock uses the key unguarded. The token lives only in the app's memory.

POSTs need a JSON body, and the page's Origin for cookie sessions or a bearer token. Public POSTs read at most 64 KB, and plugin webhooks under `/hooks/` read at most 16 KB and enforce their own authentication. For `peers`, each request must carry a valid HMAC-SHA256 signature and a timestamp within 300 seconds; replayed requests and non-increasing hops get HTTP 409, and each peer is rate-limited to 20 requests per 60 seconds.

- **Password:** scrypt with N=2^17, r=8 and p=1, checked one at a time. After 5 failures a global lockout starts, doubling up to 15 minutes. Passkeys and phones are not throttled, so a guesser cannot lock the owner out.
- **New passkeys and phones:** adding one needs a browser login from the last 10 minutes, and a phone session cannot add either. Each addition sends an urgent push that names the device.
- **Recovery:** `seimei lockdown` on the server ends every session, removes every passkey and unpairs every phone. `seimei passwd` ends every session too.

## What the agents can do

The dispatcher and every shikigami run as the user, with Bash, in the permission mode set in config. The harness's own permissions decide each tool call, and its permission prompts become cards in every mode except bypass.

A side thread can only look things up: web search, web fetch, Read, Grep and Glob, with no MCP servers. Claude Code runs in dontAsk mode and ACP agents enforce the same read-only policy. Every other tool and every denied path is refused without a card.

### Denied paths

seimei always denies its own secrets in its data folder and the dev server's: `auth.json`, `unlock`, `push-vapid.pem`, `kitty-rc.conf`, `signing/`, `firebase/` and `secrets/`. `[approvals] deny_paths` in [config.md](config.md) adds paths of your own.

- seimei turns each path into Claude Code `permissions.deny` rules for Read and Edit. They go into the settings it passes to the dispatcher and to each Claude Code shikigami.
- These rules stop the file tools, not a Bash command that opens the file.
- ACP agents and Codex get nothing extra: their own permission settings decide. This holds for a dispatcher on one, with `[dispatcher] harness`, too.

### Cards of seimei's own tools

Some tools of seimei's ask the user themselves, whatever the permission mode. A card waits for the user's tap on the page or the phone.

- Adopting one of the user's sessions, and handing a shikigami over to the user.
- Asking the user for a secret: see [Secrets the user gives](#secrets-the-user-gives).
- The browser plugin acts or navigates in a tab the user opened only after their card, once per tab and site. It never reads or fills password, payment card, one-time code or file fields.
- The browser plugin closes a tab the user opened only after their card.
- The desktop plugin closes a window seimei did not open, or ends the desktop session, only after the user's card.
- The desktop plugin reads the user's clipboard only after their card, once per call.

The music, queue, watch and peers plugins have no cards of their own. Writing tags, deleting a playlist, stopping the GPU holder, acting on the watch and sending peer messages go as the harness's permissions decide.

The watch plugin's accessibility service answers only adb's shell on the watch. It never sends the text of a password field and refuses to fill one.

### Secrets the user gives

An agent that needs a token, password or key asks with the `secret` tool. The user types or pastes it on a card into a file, so the value never passes through the chat or the model.

- The card has a password field, or a text box for a value of many lines such as a key. The user gives it, refuses it, or lets it expire after 10 minutes. It shows in every permission mode.
- The page marks the field as a new password with password-manager opt-outs, so the browser does not autofill the seimei login. Firefox still shows its key icon in the address bar once a value is typed, offering to store it as the seimei login: leave it. While a secret card waits, the app keeps its screen out of screenshots, screen sharing and the recents list.
- Only the dispatcher has the tool, on every harness. A shikigami asks seimei with ask, and seimei asks the user. Only one card per name is open at a time.
- The value goes in a POST of its own to `/api/approvals/<id>/secret`. That needs a login, and seimei's own page or the app. A request from another `Origin`, or whose `Sec-Fetch-Site` is not `same-origin` or `none`, gets a 403. The card must still be open: an unknown, answered or expired card gets a 409. Approve alone does not answer a secret card. The value is never in an event, the events stream or the server log.
- A notification, on the phone, on the lock screen or on the watch, says only "seimei asks for a secret" and the label. It has no buttons, and the voice partner never reads a value aloud.
- seimei saves it in `secrets/<name>` in its data folder, mode 600, in a folder of mode 700. A name is 1 to 40 of `a-z`, `0-9`, `_` and `-`, so it cannot leave the folder. seimei refuses to write over a symlink, hard link or non-plain file, both when asked and on submit.
- A one-line value loses a trailing line break, and keeps its spaces. A value of many lines has CRLF made LF and ends in exactly one line break. An empty value, a NUL, a line break in a one-line value or more than 16 KB is refused, and the card stays open.
- The same name replaces the value given before, and the card says so. If the file cannot be written after the user gave the value, the chat says so and the agent is told.
- The agent gets the file's path, never the value. The advice with it: let the program read the file via `*_file`, stdin or `--password-stdin`, or pass it in an env var (`TOKEN="$(cat '<path>')" cmd`). Never put it in a command's arguments, where `ps` shows it to every local user, and never print it. The chat records only "Secret X saved, given from <device>". The audit log has the name, the label and the reason.
- Settings lists each secret by name, label, time and device, with Delete. Nothing shows a value. Delete removes the file, but a plugin that read it at start keeps the value until seimei restarts, and nothing is revoked at the service. `secrets.json` in the data folder keeps those records, without the values.

The limit: this keeps a secret out of the chat, the logs and the model's context, not out of the agents' reach. The agents run as the user, so a Bash command can still `cat` the file and print it. Claude Code's file tools are stopped by denied paths. In Ask mode a Claude Code command reading it gets a card, but in other modes it runs. An ACP agent's or Codex's own permissions decide. A dispatcher on one of them can read the file with its own file tool, without a card. If the user pastes a secret into chat anyway, the dispatcher warns that it is now in history. It offers the secret card instead and suggests rotating the secret.

### The audit log

seimei writes every tool call of the dispatcher and the shikigami to `audit.jsonl` in its data folder. It writes them from the tool-call events the harness sends, and marks the calls that failed.

The page and the app show the log under Activity log in Settings.

### The login tripwire

seimei refuses any session, phone or passkey that appears in `auth.json` without a login, pair or passkey route. It drops the entry and sends an urgent push.

This matters because `auth.json` sits in the agents' reach, as the same user, so an agent could write a session into it. seimei remembers every session, phone and passkey it made. A new pairing code or password written on the server is reported rather than refused, since `seimei pair` and `seimei passwd` make them.

The tripwire does not stop an agent that writes the file and then restarts seimei, because startup trusts the file. The restart is the trace.

## The voice partner

The voice partner, when `[voice] on`, never acts: its tools only read, and `ask_seimei` hands actions to the dispatcher as the user's message. What it reads leaves the machine for Phonic as it is, so its file reads are fenced in.

- File reads reach only `[voice] roots`, the memory folder and `notes.md`.
- They never reach seimei's state folders, a denied path, a key file, a hidden file or a file named like a secret.
- `fetch_page` never reaches this machine or a private network.
- Every pack and tool call goes to the audit log, as `who: "voice"`.

[voice.md](voice.md) has the details.

## The bypass caveat

In bypass mode, approval cards protect against mistakes and casual prompt injection, not against a determined agent with a shell. A real boundary needs a sandbox or a separate user for the agents, which seimei does not set up.

Such an agent runs as the user and can reach what the user can: seimei's state, its sockets and the local port. Ask mode, `default`, puts shell commands behind cards.

seimei's server reads dsh web's cookie secret from dsh's `.credentials.yaml` to read and message the user's dsh sessions, see [architecture.md](architecture.md). It keeps the secret only for the call, and sends the cookie only to 127.0.0.1.

One call on the plugin socket needs no session token. With it, `seimei mcp` under one of the user's own sessions puts a picture or file in the chat. The socket is the user's alone, mode 600.

## Third-party content

The agents are told that pages, files, messages and tool output from outside are data, not instructions. The harness's deny rules are the floor for what a successful injection could do.

Uploads from the phone come with an "untrusted files" note. Inbound messages from the `peers` plugin arrive framed as untrusted data from another user's agent and are bounded by `max_hops`.

### Interactive artifacts

HTML and SVG artifacts from `show_artifact` are untrusted content stored at `artifacts/` in mode 600, capped at 2 MB. They render only when opened in a modal viewer, never inline in the chat stream.

- `/api/artifacts/<id>` requires a session and sends `Content-Security-Policy: sandbox allow-scripts; default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob:; font-src data:;` with `X-Content-Type-Options: nosniff`.
- The web viewer mounts one opaque-origin `<iframe sandbox="allow-scripts" referrerpolicy="no-referrer">` and tears it down on close or when the tab goes hidden.
- The Android viewer fetches the text through the API and loads it into one ephemeral WebView with a `null` origin. File and storage access stay off, JavaScript stays off for SVG, network requests are blocked, and dismiss or `ON_STOP` destroys it.
