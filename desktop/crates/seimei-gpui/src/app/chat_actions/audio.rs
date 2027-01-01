//! Cross-platform native audio engine for inline audio playback (.achip),
//! full-duplex voice calls (/api/voice/ws), and live/VAD dictation (/api/asr/ws + POST /api/asr).

use std::collections::VecDeque;
use std::io::Cursor;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample, StreamConfig};
use futures_util::{SinkExt, StreamExt};
use seimei_client::api::SeimeiClient;
use seimei_client::models::AsrStatus;
use serde_json::{Value, json};
use symphonia::core::audio::sample::Sample as SymSample;
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;

use super::dsp::{
    BARGE_CONFIG, Barge, CUT_CONFIG, Down, FRAME, PhraseEvent, Phrases, RATE, encode_wav_16k, frame_db, from_pcm16_le,
    level, to_pcm16_le,
};

pub const VOICE_SPEEDS: &[f32] = &[0.9, 1.0, 1.1, 1.2, 1.3];
const CALL_BARS: usize = 26;
const MIC_BARS: usize = 24;
const PRE_FRAMES_MAX: usize = 250;
const SLOW_ASR_MS: u64 = 6000;
const MIC_CHANNEL_CAP: usize = 32;
const MAX_PLAY_BUF_SAMPLES: usize = RATE as usize * 3;
const MAX_VOICE_NOTE_SAMPLES: usize = RATE as usize * 300;

struct StopOnDrop(Arc<AtomicBool>);
impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

// ---------------------------------------------------------------------------
// Shared audio helpers & WebSocket auth
// ---------------------------------------------------------------------------

/// Opens an authenticated WebSocket connection matching SeimeiClient's base URL, auth mode, and Origin.
async fn connect_ws(
    client: &SeimeiClient,
    rel_path: &str,
) -> Result<tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>, String> {
    let http_url = client.url(rel_path);
    let ws_url = if let Some(rest) = http_url.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = http_url.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        http_url
    };
    let mut req = ws_url.into_client_request().map_err(|e| format!("Invalid WebSocket URL: {e}"))?;
    if let Some((k, v)) = client.auth().auth_header().await.map_err(|e| e.to_string())? {
        let hv = HeaderValue::from_str(&v).map_err(|e| format!("Invalid auth header: {e}"))?;
        let name = tokio_tungstenite::tungstenite::http::header::HeaderName::from_bytes(k.as_bytes())
            .map_err(|e| format!("Invalid header name: {e}"))?;
        req.headers_mut().insert(name, hv);
    }
    if let Some(origin) = client.origin()
        && let Ok(hv) = HeaderValue::from_str(origin)
    {
        req.headers_mut().insert("origin", hv);
    }
    req.headers_mut().insert("user-agent", HeaderValue::from_static(seimei_client::device::AGENT));

    let (ws, _) = tokio::time::timeout(Duration::from_secs(15), tokio_tungstenite::connect_async(req))
        .await
        .map_err(|_| "WebSocket connection timed out".to_string())?
        .map_err(|e| format!("WebSocket connection failed: {e}"))?;
    Ok(ws)
}

fn spawn_mono_input_capture(tx: mpsc::Sender<Vec<f32>>) -> Result<(u32, Arc<AtomicBool>), String> {
    let host = cpal::default_host();
    let device = host.default_input_device().ok_or_else(|| "No microphone found on this device".to_string())?;
    let supported = device.default_input_config().map_err(|e| format!("Microphone config unavailable: {e}"))?;
    let sample_rate = supported.sample_rate();
    let channels = usize::from(supported.channels()).max(1);
    let fmt = supported.sample_format();
    let cfg: StreamConfig = supported.into();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = stop.clone();

    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<Result<(), String>>(1);

    std::thread::Builder::new()
        .name("seimei-mic-in".into())
        .spawn(move || {
            let err_cb = |e: cpal::Error| eprintln!("seimei-gpui audio input error: {e}");
            let build_res = match fmt {
                SampleFormat::F32 => build_in::<f32>(&device, cfg, channels, tx, err_cb),
                SampleFormat::I16 => build_in::<i16>(&device, cfg, channels, tx, err_cb),
                SampleFormat::U16 => build_in::<u16>(&device, cfg, channels, tx, err_cb),
                SampleFormat::I32 => build_in::<i32>(&device, cfg, channels, tx, err_cb),
                SampleFormat::F64 => build_in::<f64>(&device, cfg, channels, tx, err_cb),
                other => Err(format!("Unsupported microphone format: {other:?}")),
            };
            let stream = match build_res {
                Ok(s) => s,
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                    return;
                }
            };
            if let Err(e) = stream.play() {
                let _ = ready_tx.send(Err(format!("Couldn't start microphone: {e}")));
                return;
            }
            let _ = ready_tx.send(Ok(()));
            while !stop_thread.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(25));
            }
            drop(stream);
        })
        .map_err(|e| format!("Couldn't start microphone thread: {e}"))?;

    ready_rx.recv_timeout(Duration::from_secs(3)).map_err(|_| "Timed out opening microphone".to_string())??;

    Ok((sample_rate, stop))
}

fn build_in<T>(
    device: &cpal::Device,
    cfg: StreamConfig,
    channels: usize,
    tx: mpsc::Sender<Vec<f32>>,
    err_cb: impl FnMut(cpal::Error) + Send + 'static,
) -> Result<cpal::Stream, String>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    device
        .build_input_stream(
            cfg,
            move |data: &[T], _| {
                if data.is_empty() {
                    return;
                }
                let mut mono = Vec::with_capacity(data.len() / channels + 1);
                for frame in data.chunks(channels) {
                    let mut sum = 0.0f32;
                    for &s in frame {
                        sum += f32::from_sample(s);
                    }
                    mono.push(sum / (frame.len().max(1) as f32));
                }
                let _ = tx.try_send(mono);
            },
            err_cb,
            None,
        )
        .map_err(|e| format!("Couldn't open microphone stream: {e}"))
}

fn build_out<T>(
    device: &cpal::Device,
    cfg: StreamConfig,
    channels: usize,
    mut fill_mono: impl FnMut(&mut [f32]) + Send + 'static,
    err_cb: impl FnMut(cpal::Error) + Send + 'static,
) -> Result<cpal::Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let mut scratch = Vec::new();
    device
        .build_output_stream(
            cfg,
            move |data: &mut [T], _| {
                let frames = data.len() / channels.max(1);
                scratch.resize(frames, 0.0);
                fill_mono(&mut scratch);
                for (i, frame) in data.chunks_mut(channels.max(1)).enumerate() {
                    let s = T::from_sample(scratch.get(i).copied().unwrap_or(0.0).clamp(-1.0, 1.0));
                    for ch in frame.iter_mut() {
                        *ch = s;
                    }
                }
            },
            err_cb,
            None,
        )
        .map_err(|e| format!("Couldn't open speaker stream: {e}"))
}

// ---------------------------------------------------------------------------
// Inline Audio Player (.achip)
// ---------------------------------------------------------------------------

struct DecodedTrack {
    samples: Vec<f32>, // interleaved
    channels: usize,
    sample_rate: u32,
}

impl DecodedTrack {
    fn total_frames(&self) -> usize {
        self.samples.len() / self.channels.max(1)
    }

    fn duration_secs(&self) -> f32 {
        if self.sample_rate == 0 {
            return 0.0;
        }
        (self.total_frames() as f32) / (self.sample_rate as f32)
    }
}

fn decode_audio_bytes(bytes: Vec<u8>, ext: Option<&str>) -> Result<DecodedTrack, String> {
    let cursor = Cursor::new(bytes);
    let mss = MediaSourceStream::new(Box::new(cursor), Default::default());
    let mut hint = Hint::new();
    if let Some(e) = ext
        && !e.is_empty()
        && e != "audio"
    {
        hint.with_extension(e);
    }
    let mut format = symphonia::default::get_probe()
        .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
        .map_err(|e| format!("Cannot decode this audio format: {e}"))?;
    let track = format.default_track(TrackType::Audio).ok_or_else(|| "No audio track found".to_string())?;
    let audio_params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or_else(|| "Missing audio codec parameters".to_string())?;
    let sample_rate = audio_params.sample_rate.unwrap_or(44_100);
    let mut channels = audio_params.channels.as_ref().map(|c| c.count()).unwrap_or(2).max(1);
    let track_id = track.id;

    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(audio_params, &AudioDecoderOptions::default())
        .map_err(|e| format!("Unsupported audio codec: {e}"))?;

    let mut out = Vec::new();
    let mut scratch = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            Err(SymError::ResetRequired) => break,
            Err(_) => break,
        };
        if packet.track_id != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(buf) => {
                let ch = buf.spec().channels().count().max(1);
                channels = ch;
                scratch.resize(buf.samples_interleaved(), f32::MID);
                buf.copy_to_slice_interleaved(&mut scratch);
                out.extend_from_slice(&scratch);
            }
            Err(SymError::DecodeError(_)) | Err(SymError::IoError(_)) => continue,
            Err(_) => break,
        }
    }
    if out.is_empty() {
        return Err("Audio file contained no playable samples".into());
    }
    Ok(DecodedTrack { samples: out, channels, sample_rate })
}

struct PlayerInner {
    event_id: u64,
    track: Arc<DecodedTrack>,
    frame_pos: Arc<AtomicUsize>,
    playing: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

static ACTIVE_PLAYER: OnceLock<Mutex<Option<PlayerInner>>> = OnceLock::new();
static AUDIO_ERRORS: OnceLock<Mutex<std::collections::HashMap<u64, String>>> = OnceLock::new();

pub fn audio_error_for(event_id: u64) -> Option<String> {
    AUDIO_ERRORS.get_or_init(Default::default).lock().ok()?.get(&event_id).cloned()
}

pub fn set_audio_error(event_id: u64, msg: Option<String>) {
    if let Ok(mut m) = AUDIO_ERRORS.get_or_init(Default::default).lock() {
        match msg {
            Some(e) => {
                m.insert(event_id, e);
            }
            None => {
                m.remove(&event_id);
            }
        }
    }
}

pub fn stop_inline_audio() {
    if let Ok(mut guard) = ACTIVE_PLAYER.get_or_init(Default::default).lock()
        && let Some(prev) = guard.take()
    {
        prev.playing.store(false, Ordering::SeqCst);
        prev.stop.store(true, Ordering::SeqCst);
    }
}

pub fn toggle_existing_inline_audio(event_id: u64) -> Option<(bool, f32, f32)> {
    let guard = ACTIVE_PLAYER.get_or_init(Default::default).lock().ok()?;
    let cur = guard.as_ref()?;
    if cur.event_id != event_id {
        return None;
    }
    let was_playing = cur.playing.load(Ordering::SeqCst);
    let total = cur.track.total_frames().max(1);
    if !was_playing && cur.frame_pos.load(Ordering::SeqCst) >= total {
        cur.frame_pos.store(0, Ordering::SeqCst);
    }
    let next = !was_playing;
    cur.playing.store(next, Ordering::SeqCst);
    let elapsed = (cur.frame_pos.load(Ordering::SeqCst) as f32) / (cur.track.sample_rate.max(1) as f32);
    Some((next, elapsed, cur.track.duration_secs()))
}

pub fn seek_inline_audio(event_id: u64, ratio: f32) -> Option<(bool, f32, f32)> {
    let guard = ACTIVE_PLAYER.get_or_init(Default::default).lock().ok()?;
    let cur = guard.as_ref()?;
    if cur.event_id != event_id {
        return None;
    }
    let r = ratio.clamp(0.0, 1.0);
    let target = ((cur.track.total_frames() as f32) * r).round() as usize;
    cur.frame_pos.store(target.min(cur.track.total_frames()), Ordering::SeqCst);
    let elapsed = (cur.frame_pos.load(Ordering::SeqCst) as f32) / (cur.track.sample_rate.max(1) as f32);
    Some((cur.playing.load(Ordering::SeqCst), elapsed, cur.track.duration_secs()))
}

pub fn poll_inline_audio() -> Option<(u64, bool, f32, f32)> {
    let guard = ACTIVE_PLAYER.get_or_init(Default::default).lock().ok()?;
    let cur = guard.as_ref()?;
    let elapsed = (cur.frame_pos.load(Ordering::SeqCst) as f32) / (cur.track.sample_rate.max(1) as f32);
    let dur = cur.track.duration_secs();
    Some((cur.event_id, cur.playing.load(Ordering::SeqCst), elapsed.min(dur), dur))
}

pub fn start_inline_audio(event_id: u64, bytes: Vec<u8>, ext: Option<&str>) -> Result<f32, String> {
    stop_inline_audio();
    set_audio_error(event_id, None);
    let track = Arc::new(decode_audio_bytes(bytes, ext)?);
    let duration = track.duration_secs();

    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| "No audio output device found; click download instead.".to_string())?;
    let supported = device.default_output_config().map_err(|e| format!("Audio output unavailable: {e}"))?;
    let out_rate = supported.sample_rate();
    let out_ch = usize::from(supported.channels()).max(1);
    let fmt = supported.sample_format();
    let cfg: StreamConfig = supported.into();

    let frame_pos = Arc::new(AtomicUsize::new(0));
    let playing = Arc::new(AtomicBool::new(true));
    let stop = Arc::new(AtomicBool::new(false));

    let t_cb = track.clone();
    let pos_cb = frame_pos.clone();
    let play_cb = playing.clone();
    let stop_thread = stop.clone();

    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<Result<(), String>>(1);

    std::thread::Builder::new()
        .name("seimei-audio-play".into())
        .spawn(move || {
            let ratio = (t_cb.sample_rate as f64) / (out_rate.max(1) as f64);
            let mut frac_pos = 0.0f64;
            let mut last_atomic = 0usize;

            let fill = move |buf: &mut [f32]| {
                if !play_cb.load(Ordering::Relaxed) {
                    buf.fill(0.0);
                    return;
                }
                let atomic_now = pos_cb.load(Ordering::Relaxed);
                if atomic_now != last_atomic {
                    frac_pos = atomic_now as f64;
                }
                let total_frames = t_cb.total_frames();
                let ch = t_cb.channels.max(1);
                for slot in buf.iter_mut() {
                    let idx = frac_pos as usize;
                    if idx >= total_frames {
                        *slot = 0.0;
                        play_cb.store(false, Ordering::Relaxed);
                        pos_cb.store(total_frames, Ordering::Relaxed);
                        last_atomic = total_frames;
                        continue;
                    }
                    let base = idx * ch;
                    let mut sum = 0.0f32;
                    for c in 0..ch {
                        sum += t_cb.samples.get(base + c).copied().unwrap_or(0.0);
                    }
                    *slot = sum / (ch as f32);
                    frac_pos += ratio;
                }
                let next_idx = (frac_pos as usize).min(total_frames);
                pos_cb.store(next_idx, Ordering::Relaxed);
                last_atomic = next_idx;
            };

            let err_cb = |e: cpal::Error| eprintln!("seimei-gpui audio output error: {e}");
            let stream_res = match fmt {
                SampleFormat::F32 => build_out::<f32>(&device, cfg, out_ch, fill, err_cb),
                SampleFormat::I16 => build_out::<i16>(&device, cfg, out_ch, fill, err_cb),
                SampleFormat::U16 => build_out::<u16>(&device, cfg, out_ch, fill, err_cb),
                SampleFormat::I32 => build_out::<i32>(&device, cfg, out_ch, fill, err_cb),
                SampleFormat::F64 => build_out::<f64>(&device, cfg, out_ch, fill, err_cb),
                other => Err(format!("Unsupported output sample format: {other:?}")),
            };
            let stream = match stream_res {
                Ok(s) => s,
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                    return;
                }
            };
            if let Err(e) = stream.play() {
                let _ = ready_tx.send(Err(format!("Couldn't start playback: {e}")));
                return;
            }
            let _ = ready_tx.send(Ok(()));
            while !stop_thread.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(30));
            }
            drop(stream);
        })
        .map_err(|e| format!("Couldn't spawn audio player thread: {e}"))?;

    ready_rx.recv_timeout(Duration::from_secs(3)).map_err(|_| "Timed out starting audio playback".to_string())??;

    if let Ok(mut guard) = ACTIVE_PLAYER.get_or_init(Default::default).lock() {
        *guard = Some(PlayerInner { event_id, track, frame_pos, playing, stop });
    }
    Ok(duration)
}

// ---------------------------------------------------------------------------
// Full-Duplex Voice Call (/api/voice/ws)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct VoiceSnapshot {
    pub active: bool,
    pub status: String,
    pub muted: bool,
    pub talking: bool,
    pub playing: bool,
    pub elapsed_secs: u64,
    pub levels: [f32; CALL_BARS],
    pub error: Option<String>,
}

impl Default for VoiceSnapshot {
    fn default() -> Self {
        Self {
            active: false,
            status: "connecting".into(),
            muted: false,
            talking: false,
            playing: false,
            elapsed_secs: 0,
            levels: [0.0; CALL_BARS],
            error: None,
        }
    }
}

enum VoiceCmd {
    Mute(bool),
    Speed(f32),
    HangUp,
}

struct VoiceHandle {
    cmd_tx: mpsc::UnboundedSender<VoiceCmd>,
    snap: Arc<Mutex<VoiceSnapshot>>,
}

static VOICE_HANDLE: OnceLock<Mutex<Option<VoiceHandle>>> = OnceLock::new();
static VOICE_SPEED_PREF: OnceLock<Mutex<f32>> = OnceLock::new();
static VOICE_CONFIRM_OPEN: AtomicBool = AtomicBool::new(false);

pub fn is_voice_confirm_open() -> bool {
    VOICE_CONFIRM_OPEN.load(Ordering::Relaxed)
}

pub fn set_voice_confirm_open(open: bool) {
    VOICE_CONFIRM_OPEN.store(open, Ordering::Relaxed);
}

pub fn voice_speed_pref() -> f32 {
    VOICE_SPEED_PREF.get_or_init(|| Mutex::new(1.0)).lock().map(|g| *g).unwrap_or(1.0)
}

pub fn cycle_voice_speed_pref() -> f32 {
    let cur = voice_speed_pref();
    let idx = VOICE_SPEEDS.iter().position(|&v| (v - cur).abs() < 0.01).unwrap_or(1);
    let next = VOICE_SPEEDS[(idx + 1) % VOICE_SPEEDS.len()];
    if let Ok(mut g) = VOICE_SPEED_PREF.get_or_init(|| Mutex::new(1.0)).lock() {
        *g = next;
    }
    if let Ok(mut guard) = VOICE_HANDLE.get_or_init(Default::default).lock()
        && let Some(h) = guard.as_mut()
    {
        let _ = h.cmd_tx.send(VoiceCmd::Speed(next));
    }
    next
}

pub fn voice_snapshot() -> Option<VoiceSnapshot> {
    let guard = VOICE_HANDLE.get_or_init(Default::default).lock().ok()?;
    let h = guard.as_ref()?;
    h.snap.lock().ok().map(|s| s.clone())
}

pub fn toggle_voice_mute() -> Option<bool> {
    let guard = VOICE_HANDLE.get_or_init(Default::default).lock().ok()?;
    let h = guard.as_ref()?;
    let mut s = h.snap.lock().ok()?;
    s.muted = !s.muted;
    let _ = h.cmd_tx.send(VoiceCmd::Mute(s.muted));
    Some(s.muted)
}

pub fn hang_up_voice() {
    if let Ok(mut guard) = VOICE_HANDLE.get_or_init(Default::default).lock()
        && let Some(h) = guard.take()
    {
        let _ = h.cmd_tx.send(VoiceCmd::HangUp);
        if let Ok(mut s) = h.snap.lock() {
            s.active = false;
        }
    }
}

pub fn start_voice_session(rt: &crate::runtime::AppRuntime, client: SeimeiClient) -> Result<(), String> {
    stop_inline_audio();
    hang_up_voice();

    let (mic_tx, mut mic_rx) = mpsc::channel::<Vec<f32>>(MIC_CHANNEL_CAP);
    let (in_rate, in_stop) = spawn_mono_input_capture(mic_tx)?;

    // Open speaker output stream for partner 16 kHz PCM16 playback.
    let play_buf = Arc::new(Mutex::new(VecDeque::<f32>::new()));
    let play_db_bits = Arc::new(AtomicU64::new((-120.0f64).to_bits()));
    let out_stop = Arc::new(AtomicBool::new(false));
    let out_res = spawn_voice_output(play_buf.clone(), out_stop.clone());
    if let Err(e) = out_res {
        in_stop.store(true, Ordering::SeqCst);
        return Err(e);
    }

    let speed = voice_speed_pref();
    let snap = Arc::new(Mutex::new(VoiceSnapshot { active: true, ..Default::default() }));
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<VoiceCmd>();

    if let Ok(mut guard) = VOICE_HANDLE.get_or_init(Default::default).lock() {
        *guard = Some(VoiceHandle { cmd_tx, snap: snap.clone() });
    }

    let snap_task = snap.clone();
    rt.spawn(async move {
        let _in_guard = StopOnDrop(in_stop);
        let _out_guard = StopOnDrop(out_stop);
        let path = format!("api/voice/ws?speed={speed:.1}");
        let ws = match connect_ws(&client, &path).await {
            Ok(w) => w,
            Err(e) => {
                if let Ok(mut s) = snap_task.lock() {
                    s.active = false;
                    s.error = Some(e);
                }
                return;
            }
        };
        let (mut ws_tx, mut ws_rx) = ws.split();
        let mut down = Down::new(in_rate);
        let mut pending = Vec::<f32>::new();
        let mut barge = Barge::new(BARGE_CONFIG);
        let mut muted = false;
        let t0 = Instant::now();
        let mut stats_at = Instant::now();
        let mut meter_tick = tokio::time::interval(Duration::from_millis(80));
        let mut mic_lvl = 0.0f32;
        let mut heard_lvl = 0.0f32;
        let mut chunks_got = 0u64;
        let mut barges = 0u64;
        let mut flushes = 0u64;

        loop {
            tokio::select! {
                Some(raw) = mic_rx.recv() => {
                    let s16 = down.push(&raw);
                    pending.extend_from_slice(&s16);
                    let mut off = 0;
                    while off + FRAME <= pending.len() {
                        let mut frame = pending[off..off + FRAME].to_vec();
                        off += FRAME;
                        if muted {
                            frame.fill(0.0);
                            mic_lvl = 0.0;
                        } else {
                            let is_playing = play_buf.lock().map(|b| !b.is_empty()).unwrap_or(false);
                            let pdb = is_playing.then(|| f64::from_bits(play_db_bits.load(Ordering::Relaxed)));
                            if barge.push(&frame, pdb) {
                                barges += 1;
                                if let Ok(mut b) = play_buf.lock() {
                                    b.clear();
                                }
                                let _ = ws_tx.send(Message::Text(json!({"type":"barge"}).to_string().into())).await;
                            }
                            mic_lvl = level(&frame);
                        }
                        let pcm = to_pcm16_le(&frame);
                        if ws_tx.send(Message::Binary(pcm.into())).await.is_err() {
                            break;
                        }
                    }
                    if off > 0 {
                        pending.drain(..off);
                    }
                }
                ws_msg = ws_rx.next() => {
                    match ws_msg {
                        Some(Ok(Message::Binary(bin))) => {
                            let samples = from_pcm16_le(&bin);
                            if !samples.is_empty() {
                                chunks_got += 1;
                                heard_lvl = level(&samples);
                                play_db_bits.store(frame_db(&samples).to_bits(), Ordering::Relaxed);
                                if let Ok(mut b) = play_buf.lock() {
                                    b.extend(samples);
                                    if b.len() > MAX_PLAY_BUF_SAMPLES {
                                        let drop_n = b.len() - MAX_PLAY_BUF_SAMPLES;
                                        b.drain(..drop_n);
                                    }
                                }
                            }
                        }
                        Some(Ok(Message::Text(txt))) => {
                            if let Ok(m) = serde_json::from_str::<Value>(&txt) {
                                match m["type"].as_str().unwrap_or("") {
                                    "state" => {
                                        let st = m["state"].as_str().unwrap_or("").to_string();
                                        if let Ok(mut s) = snap_task.lock() {
                                            s.status = st.clone();
                                        }
                                        if st == "ended" {
                                            break;
                                        }
                                    }
                                    "mute" => {
                                        muted = m["muted"].as_bool().unwrap_or(false);
                                        if let Ok(mut s) = snap_task.lock() {
                                            s.muted = muted;
                                        }
                                    }
                                    "flush" => {
                                        flushes += 1;
                                        if let Ok(mut b) = play_buf.lock() {
                                            b.clear();
                                        }
                                    }
                                    "error" => {
                                        let err = m["text"].as_str().unwrap_or("Voice call error").to_string();
                                        if let Ok(mut s) = snap_task.lock() {
                                            s.error = Some(err);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                        Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                        _ => {}
                    }
                }
                Some(cmd) = cmd_rx.recv() => {
                    match cmd {
                        VoiceCmd::Mute(m) => {
                            muted = m;
                            let _ = ws_tx.send(Message::Text(json!({"type":"mute","muted":m}).to_string().into())).await;
                        }
                        VoiceCmd::Speed(sp) => {
                            let _ = ws_tx.send(Message::Text(json!({"type":"speed","speed":sp}).to_string().into())).await;
                        }
                        VoiceCmd::HangUp => {
                            let _ = ws_tx.send(Message::Text(json!({"type":"end"}).to_string().into())).await;
                            let _ = ws_tx.close().await;
                            break;
                        }
                    }
                }
                _ = meter_tick.tick() => {
                    let is_playing = play_buf.lock().map(|b| !b.is_empty()).unwrap_or(false);
                    if !is_playing {
                        heard_lvl *= 0.6;
                    }
                    let talking = !muted && barge.talking();
                    let bar_val = if muted { 0.0 } else if is_playing && !talking { heard_lvl } else { mic_lvl };
                    if let Ok(mut s) = snap_task.lock() {
                        s.levels.rotate_left(1);
                        s.levels[CALL_BARS - 1] = bar_val;
                        s.elapsed_secs = t0.elapsed().as_secs();
                        s.talking = talking;
                        s.playing = is_playing;
                    }
                    if stats_at.elapsed() >= Duration::from_secs(10) {
                        stats_at = Instant::now();
                        let _ = ws_tx.send(Message::Text(json!({
                            "type": "stats",
                            "client": "gpui",
                            "rate": in_rate,
                            "got": chunks_got,
                            "barges": barges,
                            "flushes": flushes,
                            "muted": muted,
                            "echo": (barge.echo * 10.0).round() / 10.0,
                        }).to_string().into())).await;
                    }
                }
            }
        }

        if let Ok(mut s) = snap_task.lock() {
            s.active = false;
        }
    });

    Ok(())
}

fn spawn_voice_output(play_buf: Arc<Mutex<VecDeque<f32>>>, stop: Arc<AtomicBool>) -> Result<(), String> {
    let host = cpal::default_host();
    let device = host.default_output_device().ok_or_else(|| "No speaker found on this device".to_string())?;
    let supported = device.default_output_config().map_err(|e| format!("Speaker config unavailable: {e}"))?;
    let out_rate = supported.sample_rate();
    let out_ch = usize::from(supported.channels()).max(1);
    let fmt = supported.sample_format();
    let cfg: StreamConfig = supported.into();
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<Result<(), String>>(1);

    std::thread::Builder::new()
        .name("seimei-voice-out".into())
        .spawn(move || {
            let ratio = (RATE as f64) / (out_rate.max(1) as f64);
            let mut acc = 0.0f64;
            let mut cur_sample = 0.0f32;

            let fill = move |out: &mut [f32]| {
                let Ok(mut q) = play_buf.lock() else {
                    out.fill(0.0);
                    return;
                };
                for slot in out.iter_mut() {
                    acc += ratio;
                    let steps = acc.floor() as usize;
                    acc -= steps as f64;
                    for _ in 0..steps {
                        cur_sample = q.pop_front().unwrap_or(0.0);
                    }
                    *slot = cur_sample;
                }
            };
            let err_cb = |e: cpal::Error| eprintln!("seimei-gpui voice output error: {e}");
            let stream_res = match fmt {
                SampleFormat::F32 => build_out::<f32>(&device, cfg, out_ch, fill, err_cb),
                SampleFormat::I16 => build_out::<i16>(&device, cfg, out_ch, fill, err_cb),
                SampleFormat::U16 => build_out::<u16>(&device, cfg, out_ch, fill, err_cb),
                SampleFormat::I32 => build_out::<i32>(&device, cfg, out_ch, fill, err_cb),
                SampleFormat::F64 => build_out::<f64>(&device, cfg, out_ch, fill, err_cb),
                other => Err(format!("Unsupported speaker format: {other:?}")),
            };
            let stream = match stream_res {
                Ok(s) => s,
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                    return;
                }
            };
            if let Err(e) = stream.play() {
                let _ = ready_tx.send(Err(format!("Couldn't start speaker: {e}")));
                return;
            }
            let _ = ready_tx.send(Ok(()));
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(25));
            }
            drop(stream);
        })
        .map_err(|e| format!("Couldn't spawn voice output thread: {e}"))?;

    ready_rx.recv_timeout(Duration::from_secs(3)).map_err(|_| "Timed out opening speaker".to_string())??;
    Ok(())
}

// ---------------------------------------------------------------------------
// Dictation / ASR (/api/asr/ws + VAD phrase-cut POST /api/asr + voice_note)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct AsrUiState {
    pub transcribing: bool,
    pub partial: String,
    pub elapsed_secs: u64,
    pub levels: [f32; MIC_BARS],
}

#[derive(Default)]
struct AsrSnapshot {
    transcribing: bool,
    partial: String,
    elapsed_secs: u64,
    levels: [f32; MIC_BARS],
    finalized_chunks: VecDeque<String>,
    voice_note_wav: Option<Vec<u8>>,
    error: Option<String>,
    done: bool,
}

struct AsrHandle {
    cmd_tx: mpsc::UnboundedSender<bool>,
    snap: Arc<Mutex<AsrSnapshot>>,
}

static ASR_HANDLE: OnceLock<Mutex<Option<AsrHandle>>> = OnceLock::new();
static ASR_STATUS_CACHE: OnceLock<Mutex<AsrStatus>> = OnceLock::new();
static DICTATED_TRACKER: OnceLock<Mutex<String>> = OnceLock::new();

pub fn record_dictated_text(chunk: &str) {
    let trimmed = chunk.trim();
    if trimmed.is_empty() {
        return;
    }
    if let Ok(mut g) = DICTATED_TRACKER.get_or_init(Default::default).lock() {
        if !g.is_empty() {
            g.push(' ');
        }
        g.push_str(trimmed);
    }
}

pub fn take_dictated_text() -> Option<String> {
    let mut g = DICTATED_TRACKER.get_or_init(Default::default).lock().ok()?;
    if g.is_empty() { None } else { Some(std::mem::take(&mut *g)) }
}

pub fn asr_ui_snapshot() -> Option<AsrUiState> {
    let guard = ASR_HANDLE.get_or_init(Default::default).lock().ok()?;
    let h = guard.as_ref()?;
    let s = h.snap.lock().ok()?;
    Some(AsrUiState {
        transcribing: s.transcribing,
        partial: s.partial.clone(),
        elapsed_secs: s.elapsed_secs,
        levels: s.levels,
    })
}

pub fn drain_asr_finalized() -> (Vec<String>, Option<Vec<u8>>, Option<String>, bool) {
    let Ok(mut guard) = ASR_HANDLE.get_or_init(Default::default).lock() else {
        return (Vec::new(), None, None, false);
    };
    let Some(h) = guard.as_ref() else {
        return (Vec::new(), None, None, false);
    };
    let Ok(mut s) = h.snap.lock() else {
        return (Vec::new(), None, None, false);
    };
    let chunks: Vec<String> = s.finalized_chunks.drain(..).collect();
    let wav = s.voice_note_wav.take();
    let err = s.error.take();
    let done = s.done;
    drop(s);
    if done {
        *guard = None;
    }
    (chunks, wav, err, done)
}

pub fn stop_asr_session(keep: bool) {
    if let Ok(guard) = ASR_HANDLE.get_or_init(Default::default).lock()
        && let Some(h) = guard.as_ref()
    {
        let _ = h.cmd_tx.send(keep);
        if let Ok(mut s) = h.snap.lock() {
            if keep {
                s.transcribing = true;
            } else {
                s.done = true;
                s.partial.clear();
            }
        }
    }
}

pub fn start_asr_session(
    rt: &crate::runtime::AppRuntime,
    client: SeimeiClient,
    chat_id: String,
    screen: String,
    draft: String,
) -> Result<(), String> {
    stop_asr_session(false);

    let (mic_tx, mut mic_rx) = mpsc::channel::<Vec<f32>>(MIC_CHANNEL_CAP);
    let (in_rate, in_stop) = spawn_mono_input_capture(mic_tx)?;

    let snap = Arc::new(Mutex::new(AsrSnapshot::default()));
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<bool>();
    if let Ok(mut guard) = ASR_HANDLE.get_or_init(Default::default).lock() {
        *guard = Some(AsrHandle { cmd_tx, snap: snap.clone() });
    }

    let snap_task = snap.clone();
    rt.spawn(async move {
        let _in_guard = StopOnDrop(in_stop.clone());
        // Refresh /api/asr capabilities (streaming vs transcribe vs voice_note).
        let status = match client.asr_status().await {
            Ok(st) => {
                if let Ok(mut c) = ASR_STATUS_CACHE.get_or_init(Default::default).lock() {
                    *c = st.clone();
                }
                st
            }
            Err(_) => ASR_STATUS_CACHE.get_or_init(Default::default).lock().map(|g| g.clone()).unwrap_or_default(),
        };

        let is_voice_note = status.mode.as_deref() == Some("voice_note");
        let use_ws = !is_voice_note && status.streaming;
        let t0 = Instant::now();
        let mut down = Down::new(in_rate);
        let mut pcm_carry = Vec::<f32>::new();
        let mut voice_note_samples = Vec::<f32>::new();
        let mut raw_pre_frames = Vec::<Vec<f32>>::new();
        let mut meter_tick = tokio::time::interval(Duration::from_millis(80));
        let mut cur_lvl = 0.0f32;

        // Optional live WS connection.
        let mut ws_opt = if use_ws {
            match connect_ws(&client, "api/asr/ws").await {
                Ok(mut w) => {
                    let start_msg = json!({
                        "type": "start",
                        "client": "desktop",
                        "chat": chat_id,
                        "screen": screen,
                        "draft": draft.chars().rev().take(2000).collect::<String>().chars().rev().collect::<String>(),
                    });
                    if w.send(Message::Text(start_msg.to_string().into())).await.is_ok() {
                        Some(w)
                    } else {
                        None
                    }
                }
                Err(_) => None,
            }
        } else {
            None
        };
        let mut ws_ready = false;
        let mut ws_buf: Vec<Vec<u8>> = Vec::new();

        // Fallback phrase cutter when WS is disabled or falls back before `ready`.
        let mut phrases = (!is_voice_note && ws_opt.is_none()).then(|| Phrases::new(CUT_CONFIG));
        let (phrase_tx, mut phrase_rx) = mpsc::unbounded_channel::<(u64, Result<String, String>)>();
        let mut phrase_results: std::collections::BTreeMap<u64, Option<String>> = std::collections::BTreeMap::new();
        let mut next_phrase_seq = 0u64;
        let mut pending_phrases = 0usize;

        let hint = json!({
            "client": "desktop",
            "chat": chat_id,
            "screen": screen,
            "draft": draft.chars().rev().take(2000).collect::<String>().chars().rev().collect::<String>(),
        });

        let mut keep_on_end = true;
        let mut stopped = false;

        loop {
            tokio::select! {
                Some(raw) = mic_rx.recv(), if !stopped => {
                    let s16 = down.push(&raw);
                    cur_lvl = level(&s16);
                    if is_voice_note {
                        let room = MAX_VOICE_NOTE_SAMPLES.saturating_sub(voice_note_samples.len());
                        if room > 0 {
                            voice_note_samples.extend_from_slice(&s16[..s16.len().min(room)]);
                        }
                        continue;
                    }
                    pcm_carry.extend_from_slice(&s16);
                    let mut off = 0;
                    while off + FRAME <= pcm_carry.len() {
                        let frame = pcm_carry[off..off + FRAME].to_vec();
                        off += FRAME;
                        if let Some(ws) = ws_opt.as_mut() {
                            if !ws_ready && raw_pre_frames.len() < PRE_FRAMES_MAX {
                                raw_pre_frames.push(frame.clone());
                            }
                            let pcm = to_pcm16_le(&frame);
                            if ws_ready {
                                if ws.send(Message::Binary(pcm.into())).await.is_err() {
                                    ws_opt = None;
                                }
                            } else if ws_buf.len() < PRE_FRAMES_MAX {
                                ws_buf.push(pcm);
                            }
                        } else if let Some(cut) = phrases.as_mut() {
                            for pev in cut.push(frame, |seq| !phrase_results.contains_key(&seq)) {
                                match pev {
                                    PhraseEvent::Send { seq, samples } => {
                                        pending_phrases += 1;
                                        spawn_phrase_post(client.clone(), hint.clone(), seq, samples, phrase_tx.clone());
                                    }
                                    PhraseEvent::Cancel { seq } => {
                                        phrase_results.insert(seq, None);
                                    }
                                }
                            }
                        }
                    }
                    if off > 0 {
                        pcm_carry.drain(..off);
                    }
                }
                ws_msg = async {
                    match ws_opt.as_mut() {
                        Some(w) => w.next().await,
                        None => std::future::pending().await,
                    }
                } => {
                    match ws_msg {
                        Some(Ok(Message::Text(txt))) => {
                            if let Ok(m) = serde_json::from_str::<Value>(&txt) {
                                match m["type"].as_str().unwrap_or("") {
                                    "ready" => {
                                        ws_ready = true;
                                        raw_pre_frames.clear();
                                        if let Some(ws) = ws_opt.as_mut() {
                                            for chunk in ws_buf.drain(..) {
                                                let _ = ws.send(Message::Binary(chunk.into())).await;
                                            }
                                            if stopped {
                                                let _ = ws.send(Message::Text(json!({"type":"end"}).to_string().into())).await;
                                            }
                                        }
                                    }
                                    "partial" => {
                                        let p = m["text"].as_str().unwrap_or("").trim().to_string();
                                        if let Ok(mut s) = snap_task.lock() {
                                            s.partial = p;
                                        }
                                    }
                                    "final" => {
                                        let t = m["text"].as_str().unwrap_or("").trim().to_string();
                                        if let Ok(mut s) = snap_task.lock() {
                                            s.partial.clear();
                                            if !t.is_empty() {
                                                s.finalized_chunks.push_back(t);
                                            }
                                        }
                                    }
                                    "done" => {
                                        break;
                                    }
                                    "error" => {
                                        if !ws_ready {
                                            // Fallback to VAD phrase-cutting POST /api/asr.
                                            ws_opt = None;
                                            ws_buf.clear();
                                            let mut cut = Phrases::new(CUT_CONFIG);
                                            for f in raw_pre_frames.drain(..) {
                                                for pev in cut.push(f, |_| true) {
                                                    if let PhraseEvent::Send { seq, samples } = pev {
                                                        pending_phrases += 1;
                                                        spawn_phrase_post(client.clone(), hint.clone(), seq, samples, phrase_tx.clone());
                                                    }
                                                }
                                            }
                                            phrases = Some(cut);
                                        } else {
                                            let msg = m["text"].as_str().unwrap_or("Couldn't transcribe").to_string();
                                            if let Ok(mut s) = snap_task.lock() {
                                                s.error = Some(msg);
                                            }
                                            break;
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                        Some(Ok(Message::Close(_))) | None | Some(Err(_)) => {
                            if !ws_ready && !stopped {
                                ws_opt = None;
                                ws_buf.clear();
                                let mut cut = Phrases::new(CUT_CONFIG);
                                for f in raw_pre_frames.drain(..) {
                                    for pev in cut.push(f, |_| true) {
                                        if let PhraseEvent::Send { seq, samples } = pev {
                                            pending_phrases += 1;
                                            spawn_phrase_post(client.clone(), hint.clone(), seq, samples, phrase_tx.clone());
                                        }
                                    }
                                }
                                phrases = Some(cut);
                            } else {
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                Some((seq, res)) = phrase_rx.recv() => {
                    pending_phrases = pending_phrases.saturating_sub(1);
                    match res {
                        Ok(txt) => {
                            phrase_results.entry(seq).or_insert_with(|| (!txt.trim().is_empty()).then(|| txt.trim().to_string()));
                        }
                        Err(e) => {
                            phrase_results.entry(seq).or_insert(None);
                            if let Ok(mut s) = snap_task.lock() {
                                s.error = Some(e);
                            }
                        }
                    }
                    while let Some(entry) = phrase_results.remove(&next_phrase_seq) {
                        next_phrase_seq += 1;
                        if let Some(txt) = entry
                            && let Ok(mut s) = snap_task.lock()
                        {
                            s.finalized_chunks.push_back(txt);
                        }
                    }
                    if stopped && pending_phrases == 0 {
                        break;
                    }
                }
                Some(keep) = cmd_rx.recv() => {
                    stopped = true;
                    keep_on_end = keep;
                    in_stop.store(true, Ordering::SeqCst);
                    if !keep {
                        if let Some(ws) = ws_opt.as_mut() {
                            let _ = ws.send(Message::Text(json!({"type":"drop"}).to_string().into())).await;
                            let _ = ws.close(None).await;
                        }
                        break;
                    }
                    if is_voice_note {
                        if voice_note_samples.len() >= (RATE as usize / 5) {
                            let wav = encode_wav_16k(&voice_note_samples);
                            if let Ok(mut s) = snap_task.lock() {
                                s.voice_note_wav = Some(wav);
                            }
                        }
                        break;
                    }
                    if let Some(ws) = ws_opt.as_mut() {
                        if ws_ready {
                            let _ = ws.send(Message::Text(json!({"type":"end"}).to_string().into())).await;
                        }
                        // Wait up to 3s for server `done` frame.
                        let deadline = tokio::time::sleep(Duration::from_secs(3));
                        tokio::pin!(deadline);
                        loop {
                            tokio::select! {
                                _ = &mut deadline => break,
                                msg = ws.next() => {
                                    match msg {
                                        Some(Ok(Message::Text(txt))) => {
                                            if let Ok(m) = serde_json::from_str::<Value>(&txt) {
                                                match m["type"].as_str().unwrap_or("") {
                                                    "final" => {
                                                        let t = m["text"].as_str().unwrap_or("").trim().to_string();
                                                        if let Ok(mut s) = snap_task.lock() {
                                                            s.partial.clear();
                                                            if !t.is_empty() {
                                                                s.finalized_chunks.push_back(t);
                                                            }
                                                        }
                                                    }
                                                    "done" => break,
                                                    _ => {}
                                                }
                                            }
                                        }
                                        _ => break,
                                    }
                                }
                            }
                        }
                        break;
                    }
                    if let Some(cut) = phrases.as_mut()
                        && let Some(PhraseEvent::Send { seq, samples }) = cut.end()
                    {
                        pending_phrases += 1;
                        spawn_phrase_post(client.clone(), hint.clone(), seq, samples, phrase_tx.clone());
                    }
                    if pending_phrases == 0 {
                        break;
                    }
                }
                _ = meter_tick.tick(), if !stopped => {
                    if let Ok(mut s) = snap_task.lock() {
                        s.levels.rotate_left(1);
                        s.levels[MIC_BARS - 1] = cur_lvl;
                        s.elapsed_secs = t0.elapsed().as_secs();
                    }
                    cur_lvl *= 0.7;
                }
            }
        }

        in_stop.store(true, Ordering::SeqCst);
        if let Ok(mut s) = snap_task.lock() {
            if keep_on_end && !s.partial.trim().is_empty() {
                let p = std::mem::take(&mut s.partial);
                s.finalized_chunks.push_back(p);
            } else {
                s.partial.clear();
            }
            s.transcribing = false;
            s.done = true;
        }
    });

    Ok(())
}

/// Posts a single VAD-cut WAV phrase to POST /api/asr with X-Seimei-Asr and a 6s hedge retry.
fn spawn_phrase_post(
    client: SeimeiClient,
    hint: Value,
    seq: u64,
    samples: Vec<f32>,
    tx: mpsc::UnboundedSender<(u64, Result<String, String>)>,
) {
    tokio::spawn(async move {
        let wav = encode_wav_16k(&samples);
        let c1 = client.clone();
        let h1 = hint.clone();
        let w1 = wav.clone();
        let mut first =
            tokio::spawn(async move { c1.asr_transcribe_with_hint(w1, Some(&h1)).await.map_err(|e| e.to_string()) });
        let res = tokio::select! {
            r = &mut first => r.unwrap_or_else(|e| Err(e.to_string())),
            _ = tokio::time::sleep(Duration::from_millis(SLOW_ASR_MS)) => {
                let c2 = client.clone();
                let h2 = hint.clone();
                let mut second = tokio::spawn(async move { c2.asr_transcribe_with_hint(wav, Some(&h2)).await.map_err(|e| e.to_string()) });
                tokio::select! {
                    r1 = &mut first => r1.unwrap_or_else(|e| Err(e.to_string())),
                    r2 = &mut second => r2.unwrap_or_else(|e| Err(e.to_string())),
                }
            }
        };
        let _ = tx.send((seq, res));
    });
}
