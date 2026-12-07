//! Things the WebView's browser engine can do for us.
use dioxus::prelude::*;

pub struct Spoken {
    /// False when voices are listed but none is Vietnamese (the engine then reads with another voice).
    pub vietnamese_voice: bool,
    /// False when the engine never started speaking.
    pub started: bool,
}

/// iOS only lets the first `speak()` happen inside a touch, so speak a silent word on the first touch of the page.
pub fn unlock_speech() {
    document::eval(
        r#"if (window.speechSynthesis && !window.__speechUnlocked) {
            window.__speechUnlocked = true;
            document.addEventListener('pointerdown', () => {
                const u = new SpeechSynthesisUtterance(' ');
                u.volume = 0;
                speechSynthesis.speak(u);
            }, { once: true });
        }"#,
    );
}

/// NFR-PERF-01/02: measures touch → next painted frame after the screen changed, and logs it.
/// Read the numbers in the WebView inspector (`window.__auraPerf`) or the device log ("AURA perf").
pub fn perf_hooks() {
    document::eval(
        r#"if (!window.__auraPerf) {
            window.__auraPerf = [];
            window.__auraMark = (name, ms) => {
                window.__auraPerf.push({ name, ms: Math.round(ms) });
                if (window.__auraPerf.length > 100) window.__auraPerf.shift();
                console.debug('AURA perf ' + name + ' ' + Math.round(ms) + 'ms');
            };
            let start = 0;
            document.addEventListener('pointerdown', () => { start = performance.now(); }, true);
            new MutationObserver(() => {
                if (!start) return;
                const t0 = start;
                start = 0;
                requestAnimationFrame(() => window.__auraMark('touch', performance.now() - t0));
            }).observe(document.body, { childList: true, subtree: true, characterData: true, attributes: true });
        }"#,
    );
}

/// A short buzz, e.g. when a 5th AAC card is tapped. Android only: iOS WebViews have no vibration.
pub fn nudge() {
    document::eval("navigator.vibrate && navigator.vibrate(60)");
}

/// NFR-SENS-04: a second click on the same control within 300 ms is dropped, so a shaky double tap counts once.
/// The PIN pad is left out: a parent may type the same digit quickly.
pub fn debounce_taps() {
    document::eval(
        r#"if (!window.__tapDebounce) {
            window.__tapDebounce = true;
            let lastEl = null, lastAt = 0;
            window.addEventListener('click', e => {
                const el = e.target.closest('button, [role=button], a');
                if (!el || el.closest('.pin-pad')) return;
                const now = performance.now();
                if (el === lastEl && now - lastAt < 300) {
                    e.stopImmediatePropagation();
                    e.preventDefault();
                    return;
                }
                lastEl = el;
                lastAt = now;
            }, true);
        }"#,
    );
}

/// NFR-SENS-03: every sound the app makes goes through one gain node, capped here; TTS uses the same level.
/// shortcut: one fixed level for every child; add a parent setting if families ask for it
const MAX_GAIN: f64 = 0.5;

/// Defines `window.__auraOut()`: the shared AudioContext's capped output. iOS starts audio only after a touch,
/// so the context is resumed on every touch until it runs.
const AUDIO_OUT: &str = r#"if (!window.__auraOut) {
    window.__auraOut = () => {
        if (!window.__auraAudio) {
            const ctx = new (window.AudioContext || window.webkitAudioContext)();
            const out = ctx.createGain();
            out.gain.value = MAX_GAIN;
            out.connect(ctx.destination);
            window.__auraAudio = { ctx, out };
            document.addEventListener('pointerdown', () => ctx.resume());
        }
        window.__auraAudio.ctx.resume();
        return window.__auraAudio;
    };
}"#;

fn with_audio(js: &str) -> String {
    format!("{}\n{js}", AUDIO_OUT.replace("MAX_GAIN", &MAX_GAIN.to_string()))
}

/// REQ-04: a soft wooden tap when the child picks an answer, never a buzzer. Synthesised, so no sound file.
pub fn wood_tap() {
    document::eval(&with_audio(
        r#"const { ctx, out } = window.__auraOut();
        const t = ctx.currentTime;
        const osc = ctx.createOscillator();
        const env = ctx.createGain();
        osc.type = 'sine';
        osc.frequency.setValueAtTime(880, t);
        osc.frequency.exponentialRampToValueAtTime(520, t + 0.08);
        env.gain.setValueAtTime(0.0001, t);
        env.gain.exponentialRampToValueAtTime(0.6, t + 0.005);
        env.gain.exponentialRampToValueAtTime(0.0001, t + 0.12);
        osc.connect(env).connect(out);
        osc.start(t);
        osc.stop(t + 0.15);"#,
    ));
}

/// UC-02: soft background sound for the calm corner, synthesised from filtered noise
/// ("rain", "wind" or "waves"); `None` stops it. Fades in and out so nothing starts abruptly.
pub fn ambient(kind: Option<&str>) {
    let kind = kind.unwrap_or("");
    document::eval(&with_audio(&format!(
        r#"const kind = '{kind}';
        const {{ ctx, out }} = window.__auraOut();
        const old = window.__auraAmbient;
        if (old) {{
            old.gain.gain.setTargetAtTime(0, ctx.currentTime, 0.3);
            setTimeout(() => old.src.stop(), 1500);
            window.__auraAmbient = null;
        }}
        if (kind) {{
            // Two seconds of brown-ish noise, looped.
            const len = ctx.sampleRate * 2;
            const buf = ctx.createBuffer(1, len, ctx.sampleRate);
            const d = buf.getChannelData(0);
            let last = 0;
            for (let i = 0; i < len; i++) {{
                last = (last + 0.02 * (Math.random() * 2 - 1)) / 1.02;
                d[i] = last * 3.5;
            }}
            const src = ctx.createBufferSource();
            src.buffer = buf;
            src.loop = true;
            const filter = ctx.createBiquadFilter();
            filter.type = kind === 'rain' ? 'highpass' : 'lowpass';
            filter.frequency.value = kind === 'rain' ? 900 : kind === 'wind' ? 500 : 350;
            const gain = ctx.createGain();
            gain.gain.value = 0;
            gain.gain.setTargetAtTime(0.35, ctx.currentTime, 0.8);
            // Waves and wind rise and fall slowly (well under 1 Hz).
            if (kind !== 'rain') {{
                const lfo = ctx.createOscillator();
                const depth = ctx.createGain();
                lfo.frequency.value = kind === 'waves' ? 0.12 : 0.07;
                depth.gain.value = 0.15;
                lfo.connect(depth).connect(gain.gain);
                lfo.start();
            }}
            src.connect(filter).connect(gain).connect(out);
            src.start();
            window.__auraAmbient = {{ src, gain }};
        }}"#
    )));
}

/// Reads `text` aloud in Vietnamese, replacing anything still being read.
pub async fn speak(text: &str) -> Spoken {
    let mut eval = document::eval(
        &r#"const text = await dioxus.recv();
        // Android's WebView has no speechSynthesis, so MainActivity.kt offers the phone's own speech engine as AuraTts.
        console.log('AURA tts: AuraTts bridge=' + !!window.AuraTts + ' speechSynthesis=' + !!window.speechSynthesis);
        if (window.AuraTts) {
            const r = AuraTts.speak(text, TTS_VOLUME);
            console.log('AURA tts: AuraTts answered ' + r);
            dioxus.send([r === 'vi', r === 'vi' || r === 'other']);
            return;
        }
        if (!window.speechSynthesis) { dioxus.send([false, false]); return; }
        // Phones load their voices a moment after the page does, so wait briefly for them.
        let voices = speechSynthesis.getVoices();
        if (voices.length === 0) {
            await new Promise(r => {
                speechSynthesis.onvoiceschanged = r;
                setTimeout(r, 1500);
            });
            voices = speechSynthesis.getVoices();
        }
        const vi = voices.find(v => v.lang.replace('_', '-').toLowerCase().startsWith('vi'));
        const u = new SpeechSynthesisUtterance(text);
        const asked = performance.now();
        // The speech engine can take a second or two to start on a phone, so wait for it to say so.
        const started = new Promise(r => {
            u.onstart = () => { window.__auraMark && window.__auraMark('tts-start', performance.now() - asked); r(true); };
            u.onerror = () => r(false);
            setTimeout(() => r(speechSynthesis.speaking), 3000);
        });
        u.lang = 'vi-VN';
        u.volume = TTS_VOLUME;
        if (vi) u.voice = vi;
        speechSynthesis.cancel();
        speechSynthesis.resume();
        speechSynthesis.speak(u);
        dioxus.send([voices.length === 0 || !!vi, await started]);"#
            .replace("TTS_VOLUME", &MAX_GAIN.to_string()),
    );
    let _ = eval.send(text.to_string());
    match eval.recv::<(bool, bool)>().await {
        Ok((vietnamese_voice, started)) => Spoken { vietnamese_voice, started },
        Err(_) => Spoken { vietnamese_voice: true, started: false },
    }
}

/// Opens the microphone and streams its loudness in dBFS (-100 to 0) about every 100 ms,
/// or `null` when the microphone can't be used (denied, missing).
/// The JS stops once [`stop_mic`] runs, or by itself after 30 s (NFR-RES-01).
pub fn start_mic() -> document::Eval {
    document::eval(
        r#"window.__micStop = false;
        let stream, ctx, timer, cap;
        const cleanup = () => {
            clearInterval(timer);
            clearTimeout(cap);
            if (stream) stream.getTracks().forEach(t => t.stop());
            if (ctx) ctx.close();
        };
        try {
            stream = await navigator.mediaDevices.getUserMedia({
                // The phone's voice filters treat breath as noise and remove it, so the bubble barely reacts. Ask for the raw signal.
                audio: { echoCancellation: false, noiseSuppression: false, autoGainControl: false },
            });
            if (window.__micStop) { cleanup(); return; }
            ctx = new (window.AudioContext || window.webkitAudioContext)();
            document.addEventListener('pointerdown', () => ctx.resume(), { once: true });
            await ctx.resume();
            const analyser = ctx.createAnalyser();
            analyser.fftSize = 1024;
            ctx.createMediaStreamSource(stream).connect(analyser);
            const buf = new Float32Array(analyser.fftSize);
            cap = setTimeout(() => { window.__micStop = true; }, 30000);
            timer = setInterval(() => {
                if (window.__micStop) { cleanup(); dioxus.send(-100); return; }
                analyser.getFloatTimeDomainData(buf);
                let sum = 0;
                for (const v of buf) sum += v * v;
                const rms = Math.sqrt(sum / buf.length);
                dioxus.send(Math.max(-100, 20 * Math.log10(rms)));
            }, 100);
            await new Promise(() => {});
        } catch (e) {
            console.error('AURA mic: ' + e + ' secure=' + window.isSecureContext + ' origin=' + location.origin);
            cleanup();
            dioxus.send(null);
        }"#,
    )
}

/// Turns the microphone off (also when the screen is left before it finished starting).
pub fn stop_mic() {
    document::eval("window.__micStop = true");
}
