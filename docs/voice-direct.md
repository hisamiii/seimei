# Direct voice mode

In direct voice mode the user talks with the dispatcher itself, and its reply streams back as speech sentence by sentence. The first sound the user hears is that reply: no filler plays before it.

It replaces the Phonic partner of [voice.md](voice.md). Phonic is the default; set `[voice] engine = "direct"` to use direct mode.

## The pipeline

The call streams microphone audio straight to speech recognition, sends the finished turn to the dispatcher, and renders the reply sentence by sentence as speech.

```
mic --PCM 16 kHz over /api/voice/ws--> server VAD + gemini-transcribe-live-1 (or OpenRouter fallback)
                                             |
                                             +--end of turn--> [voice call] message --> dispatcher --> deltas
                                                                                                         |
client <--PCM-- Gemini 3.8 TTS / HeyGen / OpenRouter, one sentence a request <-- sentence splitter <----+
```

- **The first sound is the answer.** No filler plays before the dispatcher's reply.
- **Speech is rendered in parallel pieces.** The first piece is a sentence, or a clause of 6 words, rendered whole before it plays.
- **The server logs each turn** as `voice: direct turn:` with the recognition, dispatch and first-sound timings.

## Speech to text or native audio

Direct mode supports zero-ASR native audio (`native_audio = true`, or automatic when no ASR key is set) as well as live Gemini or OpenRouter transcription.

In native-audio mode, the server VAD records 16 kHz PCM16 until `end_native_ms` (1400 ms) of silence. It saves a WAV upload and sends it straight to the dispatcher. ACP agents that advertise `promptCapabilities.audio` receive the WAV inline in zero tool calls; other harnesses receive its file path for `read_file`.

When `native_audio = false` and `[asr] google_key_file` is set, the call pre-warms a `gemini-transcribe-live-1` WebSocket session with seimei's live word list as `customVocabulary`. Microphone frames stream in real time while the user speaks, and finalized text runs through `asr/fix.rs` and `misses.log`.

Without `google_key_file`, or if Google fails, the call falls back to chopping clauses at pauses and posting WAVs to OpenRouter. It supports `google/gemini-3.5-transcribe` and `microsoft/mai-transcribe-2.5` with `keyterms`, `microsoft/mai-transcribe-2` with `phraseList`, `mistralai/voxtral-mini-transcribe-3-0`, and `google/chirp-3`.

- **VAD on the server.** The client streams the microphone nonstop over the voice socket, so one VAD serves every client in `voice/vad.rs`.
- **The end of the turn** waits for the words. At 300 ms of silence the cutter marks a pause and checks the words heard so far:
  - **finished words** end the turn after `end_finished_ms`, 1200 ms. They end in `.`, `?` or `!`, and their last word does not lead on;
  - **words that trail off** wait up to `end_trailing_ms`, 2.5 s. They end on a comma, an ellipsis or no stop. They also trail off on words such as "and", "but", "so", "like", "um", or their Russian peers;
  - **speech in the pause** goes on in the same turn. A filler such as "um" is speech, so it starts the wait again, and its words trail off.
- **Far voices** open no turn. The call learns the user's level from the turns it sends. A turn's level is the 80th percentile of its voice frames, and the user's is the quietest of their last 5 turns.
- **The gate.** Voice must reach the user's level less `near_db`, 15 dB, and never less than `floor_db`, -60 dBFS.
- **Fillers alone** make no turn: "Mm. Um." goes nowhere.
- **While seimei speaks**, the server keeps only the last 500 ms of the microphone, since it may be seimei's echo. A `barge` from the client turns that pre-roll into the start of a turn and streams it immediately.

## How a turn reaches the dispatcher and comes back

The dispatcher runs as one long agent session, and `Turns::delta` already flashes its reply as `delta` events while it is written.

- **The message.** At the end of the turn the call sends `[voice call] <the words>` through `Dispatcher::send_spoken`. Notes follow if the user cut seimei off or continued a previous message.
- **The thread.** The user's words are a `user` event with `voice` and `spoken` set. The reply is the usual `assistant` event answering it. The chat shows both as plain messages with a small wave mark, and the call's end writes no summary.
- **The reply back.** Delta events carry `re`, the id of the message they answer. The call speaks the chat-lane deltas whose `re` is one of its own messages.
- **Sentence by sentence.** The splitter in `voice/speech.rs` cuts after a full stop, or after a clause of 6 words for the first piece. Two pieces render at a time, and they play in order.
- **News while the call is on.** A reply to a shikigami's or a timer's event is spoken whole, once the user is quiet.
- **The reply style.** The `[voice call]` line of `dispatcher.md` asks for the answer first, plain short sentences and no markdown. For a slow action it says "on it" and reports when done.
- **Effort stays as it is.** Changing effort per turn can cost the cached context, and low effort answered no faster.

### Why the turn starts only at the end

Starting the dispatcher's turn at the first pause, with later speech folded in, would save little. A message sent mid-turn folds in only after a tool call, so a text-only turn finishes first.

## Text to speech: direct Gemini TTS, HeyGen or OpenRouter

Direct mode checks TTS providers in order: direct Google Gemini TTS, HeyGen, then OpenRouter. All output is resampled to 16 kHz mono PCM16 on the server.

### Direct Google Gemini TTS

When `[voice] google_key_file` or `[asr] google_key_file` is set, each piece calls Gemini's `:generateContent` endpoint with `responseModalities: ["AUDIO"]`.

- **Models.** `gemini-3.8-flash-lite-tts` is the default for low latency; `gemini-3.8-flash-tts` trades speed for higher expressiveness.
- **Voice and style.** `google_tts_voice` defaults to `Zephyr` and also accepts custom Voice Design IDs (`voice_...`). `google_tts_instructions` sets `speechMetadata.style` on each piece without putting directions in the spoken text.
- **Fallback.** When Google fails, it rests and falls back to HeyGen or OpenRouter unless `tts_fallback = false`. It rests 10 minutes on refusal, `Retry-After` on 429, and 30 s on 5xx or timeout.

### OpenRouter TTS

OpenRouter's `/audio/speech` supports `google/gemini-3.8-flash-lite-tts`, `google/gemini-3.8-flash-tts`, and HeyGen (`heygen/heygen-voice-1-turbo`, voice `bram`). When `tts_instructions` is set, it is passed as `instructions` on `/audio/speech`.

| model | 2 words | 16 words | per hour of speech |
|---|---|---|---|
| HeyGen Voice Turbo | 0.69 to 0.89 s | 0.53 to 0.66 s | about $0.22 |
| HeyGen Voice | 1.6 to 2.1 s | 0.85 s | about $0.81 |
| ElevenLabs Flash v2.5 | 0.39 s | 0.46 s | about $2.20 |
| Fish Drama 3 | 0.4 to 0.8 s | n/a | about $0.55, later $2.70 |
| MAI-Voice-2.1 Flash | 1.18 s | n/a | about $0.80 |

- **How it was measured.** Each figure is a median over a warm connection. Russian was checked by running MAI-Transcribe-2 on the audio.
- **The voice** is `[voice] tts_voice`, `bram` by default. Any supported voice id works, and `tts_model` takes any OpenRouter speech model.
- **HeyGen's free variant** allows 50 requests a day, and a 10 minute call needs about 100.
- An hour of speech is about 54,000 characters.

### A voice from the user's HeyGen account

A voice designed or cloned in the user's HeyGen account speaks on HeyGen's own API: OpenRouter answers "Voice not found" for it. `[voice] heygen_voice` turns this on, with the key in `heygen_key_file`.

- **The request.** Each piece goes to `/v3/models/audio/tts/stream` as PCM at 16 kHz, read whole. The whole piece comes 0.1 to 0.4 s after its first audio, which came at 0.3 to 0.8 s.
- **The first sound.** On the QA server it came 1.48 s after the end of speech, against 1.76 to 2.32 s with bram on OpenRouter.
- **The fallback.** When HeyGen fails, `tts_voice` on OpenRouter speaks the piece, unless `tts_fallback = false`. HeyGen then rests for a while:
  - 10 minutes after a refusal, such as 402 for no credit;
  - the `Retry-After` time after a 429;
  - 30 s after a timeout, a 5xx or a dropped link. No first audio in 2 s counts as a timeout.
- **The log.** Each fallback logs `voice: heygen:` with HeyGen's answer, and each turn's `direct turn:` line says who spoke the first sound.
- **The models.** `heygen-voice-1-turbo` uses credit from the account's wallet. `heygen-voice-1-turbo-free` has rate limits and shared capacity.

## Languages

A call takes English and the `additional_languages` of `[voice]`, such as Russian.

- **Speech recognition.** MAI takes one language hint, and transcribes the other language under it too. The call's hint is `[asr] language` at first, then the language of the user's last turn. Detection without a hint did worse on short Russian: "okay, do it" came back half in Latin letters. The word list does not hurt Russian.
- **The message.** A turn mostly in Cyrillic is Russian, or the Cyrillic language of `additional_languages`. The `[voice call]` message then says which language the user spoke, so the dispatcher answers in it.
- **The voice.** HeyGen detects the language of each piece, and the voice speaks Russian too. The splitter cuts Cyrillic sentences as it cuts English.

## Speed

The call bar's speed button sets how fast seimei talks, from 0.9 to 1.3. It is 1 by default, kept on the device and sent with the call as `?speed=`.

- **HeyGen ignores speed** for voices designed or cloned in an account. So the server stretches each piece in time at the same pitch, before it goes down. It overlaps 20 ms frames, each placed where it best goes on from the last.
- **A new speed counts from seimei's next words.** The client sends it during the call as `{"type": "speed"}`, and the next call starts with it too.

## Barge-in

The client keeps its own barge detector, the one in `web/pcm.js` and the app. The echo canceller in the app works under it.

- **The client cuts at once.** It drops its queued audio and sends `barge`.
- **The server stops speaking.** It drops the pieces still to render and opens the microphone, with its last 500 ms as the start of the turn.
- **The dispatcher hears it.** The next message says what the user heard before the cut. The running turn goes on, since it may be doing work.

### Speech that goes on from the last message

The user may go on after the turn went out: after a long pause, or over seimei's first words. Then the user and seimei get one answer, not two.

- **When it counts.** The reply to the last message has not come yet, and the user says real words: not fillers, not a far voice. A barge during that reply counts at once.
- **The reply stops.** What is still to say is dropped, the client flushes its audio, and the rest of that reply is not spoken.
- **One message completes the other.** The new words go out with a note: they go on from the last message, and the user heard so much of the reply.
- **The dispatcher answers once.** It folds the message into its running turn at the next step. Its reply from then on answers the new message, so that is what is spoken.

## Hanging up and muting

The dispatcher can end the call or pause it, as the user's red and mute buttons do. Its three tools are `end_call`, `mute_call` and `unmute_call`.

- **In order with the words.** A tool flashes a `call` event into the event stream, right after the reply text before it. The call marks the speech pieces so far.
- **It acts right after those words.** Once the client has played the marked pieces, plus 400 ms for its buffer and the network, the call hangs up or mutes. The words after the tool are held back and never spoken. A turn that goes on does not delay it.
- **A mute pauses both ways.** The client's mic mutes, and seimei's voice stops: what plays and what is queued is cut. New replies only land in the chat as text. A short falling tone marks it. The user's own mute button pauses the same way, with no tone.
- **The clients show it.** The server sends `{"type": "mute", "muted": true}`, and the page, the app and the watch set their mute button from it. The server also ignores the mic while muted, so a client that does not mute itself changes nothing.
- **Unmuting.** The user's button unmutes and tells the server. A message the user types in the chat unmutes too, and goes to the dispatcher as a normal message. `unmute_call` unmutes at once. Each unmute but the button's plays a short rising tone.
- **A timed mute.** `mute_call` takes `seconds`, from 1 to 3600. The call unmutes itself then, with the rising tone. A time watch counts whole minutes, so it suits only longer mutes.
- **The server log** says how long each took, for example "the mute went out 813 ms after seimei asked".

## Config

These keys under `[voice]` set direct mode.

| key | default | what |
|---|---|---|
| `engine` | `"phonic"` | `"direct"` for this mode |
| `native_audio` | `false` | send turn WAV straight to the dispatcher (zero ASR) |
| `end_native_ms` | `1400` | silence in ms that ends a turn in native-audio mode |
| `google_tts_model` | `"gemini-3.8-flash-lite-tts"` | direct Gemini TTS model |
| `google_tts_voice` | `"Zephyr"` | direct Gemini prebuilt or designed voice id |
| `google_tts_instructions` | `""` | optional style instructions for direct Gemini TTS |
| `google_key_file` | `""` | optional Google key file override for TTS |
| `tts_model` | `"heygen/heygen-voice-1-turbo"` | the speech model on OpenRouter |
| `tts_voice` | `"bram"` | its voice |
| `tts_instructions` | `""` | optional style instructions for OpenRouter TTS |
| `heygen_voice` | `""` | a voice in the user's HeyGen account |
| `heygen_model` | `"heygen-voice-1-turbo"` | HeyGen's speech model |
| `heygen_key_file` | `"~/.config/heygen/api_key"` | the HeyGen API key |
| `tts_fallback` | `true` | fall back to HeyGen or OpenRouter when primary TTS fails |
| `end_finished_ms` | `1200` | the silence that ends a turn whose words sound finished |
| `end_trailing_ms` | `2500` | the silence that ends a turn whose words trail off |
| `near_db` | `15` | how far under the user's level speech is someone else's |
| `floor_db` | `-60` | the least level of the user's voice, in dBFS |

Keys and `zdr` come from `[asr]`, so direct mode needs either `[asr] google_key_file` or `[asr] key_file` set up.

## Risks

Most risks are about speed and about services outside seimei.

- **Speech recognition sets the stops.** The recognizer may end a fragment with a full stop, ending the turn at 1200 ms. Later speech continues that message, keeping one answer.
- **The dispatcher may be busy.** A voice message during another turn folds into it, and the answer waits for that turn's next step.
- **The dispatcher's speed is the floor.** Its 2 to 4 s to the first word set the answer's time.
- **Echo.** The server holds the microphone while seimei speaks, so it relies on the client's barge to hear the user over it.

## What leaves the machine

With `google_key_file` set, audio and spoken reply pieces go directly to Google's Gemini API (`generativelanguage.googleapis.com`). Without it, audio and spoken pieces go through OpenRouter, where `[asr] zdr` asks for providers that keep no data.

With `heygen_voice` set, spoken pieces go straight to HeyGen's API.
