# seimei docs

Start with [install.md](install.md), then [reach.md](reach.md) to bring seimei to the phone. Read [security.md](security.md) before you pick a permission mode.

- [architecture.md](architecture.md): what runs where, sessions, events, cards, files, the code map and the tests.
- [v1-contract.md](v1-contract.md): v1.0 wire and config contract for `HarnessRegistry`, `/api/panels`, `[workers].permissions`, and hooks.
- [ui-ia.md](ui-ia.md): cross-client v1.0 IA and Material 3 Expressive contract for Web, Android, iOS 26, and GPUI Desktop.
- [V1_M3E_FULL_AUDIT.md](V1_M3E_FULL_AUDIT.md): screen-by-screen M3E, wording, contrast, and verification audit for the web, phone, and wear clients.
- [V1_UX_SPEC_IMPLEMENTATION.md](V1_UX_SPEC_IMPLEMENTATION.md): v1.0 UX spec implementation across web, phone, and Wear OS 6 with verification results.
- [install.md](install.md): requirements, install from a release or from source, the phone app, removal.
- [reach.md](reach.md): HTTPS in front of seimei with Tailscale, a Cloudflare tunnel or a reverse proxy.
- [config.md](config.md): every key of `config.toml`, permission modes, denied paths, the command line, the kitty bridge and the environment.
- [security.md](security.md): who can reach seimei, what the agents can do, the cards, and the limits of bypass mode.
- [plugins.md](plugins.md): the built-in plugins, the agent display and browser, external MCP servers, and how to write a plugin.
- [asr.md](asr.md): dictation, its word list and fixer, privacy, and the mic in the clients.
- [voice.md](voice.md): voice mode, the partner's context and tools, the client socket, and what leaves the machine.
- [voice-direct.md](voice-direct.md): direct voice mode, where the dispatcher is the voice: turn taking, pre-think, speech and its latency.
- [watch-adb.md](watch-adb.md): adb on the server reaching the watch's adbd through the watch app, with its wifi off.
- [dispatcher-harness.md](dispatcher-harness.md): architecture and capability matrix for running the dispatcher on Claude Code, ACP or Codex.
- [multi-project.md](multi-project.md): conventions, 3-tier memory templates, and `triggers.toml` cues for juggling multiple projects in one stream.
- [troubleshooting.md](troubleshooting.md): logs, a page that does not load, logins, failed turns, notifications, a leak.
- [windows.md](windows.md): building and running seimei on Windows, what works and what stays Unix-only.

To contribute, read [CONTRIBUTING.md](../CONTRIBUTING.md) and [AGENTS.md](../AGENTS.md). Report security problems as [SECURITY.md](../SECURITY.md) says.
