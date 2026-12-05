// Runs in every page [browser~] shows, before the page's own scripts.  It routes the page's
// Web Audio and <audio>/<video> into rpd, gives the page rpd's signal as its microphone,
// a Web MIDI port pair named "rpd", and window.rpd for messages.  Everything goes back to
// rpd through the __rpd binding (DevTools protocol); rpd calls __rpdIn / __rpdMsg /
// __rpdMidi.
(() => {
  if (window.__rpdInit) return;
  window.__rpdInit = true;
  const SR = __SR__;
  // NATIVE: shown through rpd-cef, which takes the page's audio itself and hears what the page
  // posts as tagged console messages.  Otherwise headless Chromium, its __rpd binding.
  const NATIVE = __NATIVE__;
  const send = NATIVE ? ((d) => (s) => d('\u0001rpd' + s))(console.debug.bind(console)) : (s) => __rpd(s);
  const post = (o) => { try { send(JSON.stringify(o)); } catch (e) {} };
  const b64 = (buf) => {
    const u = new Uint8Array(buf);
    let s = '';
    for (let i = 0; i < u.length; i += 0x8000) s += String.fromCharCode.apply(null, u.subarray(i, i + 0x8000));
    return btoa(s);
  };
  const unb64 = (s) => {
    const b = atob(s), u = new Uint8Array(b.length);
    for (let i = 0; i < b.length; i++) u[i] = b.charCodeAt(i);
    return new Float32Array(u.buffer);
  };

  // ---- messages: rpd.send(...) -> outlet; rpd.on(f) / rpd.onmessage / 'rpd' events <- inlet
  const subs = [];
  window.rpd = {
    send: (...a) => post({ t: 'm', a: a.map((x) => (typeof x === 'number' ? x : String(x))) }),
    on: (f) => { subs.push(f); },
    onmessage: null,
    sampleRate: SR,
  };
  window.__rpdMsg = (a) => {
    try { if (window.rpd.onmessage) window.rpd.onmessage(...a); } catch (e) { console.error(e); }
    for (const f of subs) { try { f(...a); } catch (e) { console.error(e); } }
    window.dispatchEvent(new CustomEvent('rpd', { detail: a }));
  };

  // ---- right-click: the page's own menu if it has one, else rpd draws a browser menu
  window.addEventListener('contextmenu', (e) => {
    setTimeout(() => {
      if (e.defaultPrevented) return;
      const t = e.target;
      const a = t && t.closest ? t.closest('a[href]') : null;
      const ed = t && (t.isContentEditable || (t.matches && t.matches('input, textarea, [contenteditable]')));
      const sel = String(window.getSelection() || '');
      post({ t: 'ctx', x: e.clientX, y: e.clientY, link: a ? a.href : '', sel: sel.length > 0, edit: !!ed });
    }, 0);
  });
  // copying in the page puts the text on rpd's clipboard
  document.addEventListener('copy', () => setTimeout(() => {
    const ae = document.activeElement;
    let s = String(window.getSelection() || '');
    if (!s && ae && typeof ae.selectionStart === 'number') s = ae.value.slice(ae.selectionStart, ae.selectionEnd);
    if (s) post({ t: 'clip', s });
  }, 0), true);
  document.addEventListener('cut', () => {
    const ae = document.activeElement;
    let s = String(window.getSelection() || '');
    if (!s && ae && typeof ae.selectionStart === 'number') s = ae.value.slice(ae.selectionStart, ae.selectionEnd);
    if (s) post({ t: 'clip', s });
  }, true);

  // ---- audio out: every context's destination is a gain node tapped into rpd
  const AC = window.AudioContext || window.webkitAudioContext;
  if (!AC) return; // (no Web Audio: no audio, mic or MIDI either)
  const destDesc = Object.getOwnPropertyDescriptor(BaseAudioContext.prototype, 'destination');
  const realDest = (ctx) => destDesc.get.call(ctx);
  let ctxs = 0;
  // The tap is an AudioWorklet: it runs on the audio thread and hands each 1024 frames over
  // by message, so nothing is lost when the page's main thread is busy.  (A ScriptProcessor
  // drops whole 128-frame quanta then.)  Pages whose CSP forbids the blob: module fall back
  // to the ScriptProcessor.
  const TAP = `registerProcessor('rpd-tap', class extends AudioWorkletProcessor {
    constructor() { super(); this.b = new Float32Array(2048); this.n = 0; }
    process(ins) {
      const i = ins[0], L = i[0], R = i[1] || L;
      if (!L) return true;
      for (let k = 0; k < L.length; k++) {
        this.b[2 * this.n] = L[k]; this.b[2 * this.n + 1] = R[k];
        if (++this.n === 1024) { this.port.postMessage(this.b, [this.b.buffer]); this.b = new Float32Array(2048); this.n = 0; }
      }
      return true;
    }
  });`;
  const tapData = 'data:application/javascript;base64,' + btoa(TAP);
  const tapUrl = URL.createObjectURL(new Blob([TAP], { type: 'application/javascript' }));
  const ship = (id, f) => {
    let loud = false;
    for (let i = 0; i < f.length; i += 16) if (f[i] !== 0) { loud = true; break; }
    if (!loud) post({ t: 'a0', c: id, n: f.length / 2 });
    else post({ t: 'a', c: id, d: b64(f.buffer) });
  };
  const viaScriptProcessor = (ctx, g, id) => {
    const sp = ctx.createScriptProcessor(1024, 2, 2);
    sp.channelCountMode = 'explicit';
    sp.channelInterpretation = 'speakers';
    g.connect(sp);
    sp.connect(realDest(ctx));
    sp.onaudioprocess = (e) => {
      const L = e.inputBuffer.getChannelData(0), R = e.inputBuffer.getChannelData(1);
      const f = new Float32Array(L.length * 2);
      for (let i = 0; i < L.length; i++) { f[2 * i] = L[i]; f[2 * i + 1] = R[i]; }
      ship(id, f);
    };
  };
  const tap = (ctx) => {
    if (ctx.__rpdTap) return ctx.__rpdTap;
    const id = ++ctxs;
    const g = ctx.createGain();
    g.channelCount = 2;
    g.channelCountMode = 'explicit';
    g.channelInterpretation = 'speakers';
    Object.defineProperty(g, 'maxChannelCount', { value: 2 });
    ctx.__rpdTap = g;
    const wl = ctx.audioWorklet;
    if (!wl || typeof AudioWorkletNode === 'undefined') { viaScriptProcessor(ctx, g, id); return g; }
    wl.addModule(tapData).catch(() => wl.addModule(tapUrl)).then(() => {
      const n = new AudioWorkletNode(ctx, 'rpd-tap', { numberOfInputs: 1, numberOfOutputs: 1, outputChannelCount: [2],
        channelCount: 2, channelCountMode: 'explicit', channelInterpretation: 'speakers' });
      n.port.onmessage = (e) => ship(id, e.data);
      g.connect(n);
      n.connect(realDest(ctx)); // (outputs silence; connected so the context keeps pulling it)
    }).catch(() => viaScriptProcessor(ctx, g, id));
    return g;
  };
  if (!NATIVE) Object.defineProperty(BaseAudioContext.prototype, 'destination', {
    configurable: true,
    get() {
      if (typeof OfflineAudioContext !== 'undefined' && this instanceof OfflineAudioContext) return realDest(this);
      return tap(this);
    },
  });
  // contexts run at rpd's sample rate, so the audio needs no resampling
  class RpdAudioContext extends AC {
    constructor(o) { super(Object.assign({}, o || {}, { sampleRate: SR })); }
  }
  window.AudioContext = RpdAudioContext;
  window.webkitAudioContext = RpdAudioContext;

  // <audio> / <video>: through a shared context (cross-origin media without CORS stays silent)
  let mctx = null;
  const routed = new WeakSet();
  const route = (el) => {
    if (routed.has(el)) return;
    routed.add(el);
    try {
      mctx = mctx || new RpdAudioContext();
      mctx.createMediaElementSource(el).connect(mctx.destination);
      if (mctx.state !== 'running') mctx.resume();
    } catch (e) { console.warn('rpd: media not routed', e); }
  };
  if (!NATIVE) {
    const play = HTMLMediaElement.prototype.play;
    HTMLMediaElement.prototype.play = function () { route(this); return play.apply(this, arguments); };
    document.addEventListener('play', (e) => { if (e.target instanceof HTMLMediaElement) route(e.target); }, true);
  }

  // ---- audio in: getUserMedia gives rpd's signal (inlets 1 and 2)
  const q = [];
  let qn = 0;
  window.__rpdIn = (s) => {
    const f = unb64(s);
    q.push(f);
    qn += f.length;
    while (qn > SR * 2 && q.length > 1) qn -= q.shift().length; // keep at most 1 s
  };
  let mic = null;
  const micStream = () => {
    if (mic) return mic;
    const ctx = new RpdAudioContext();
    const sp = ctx.createScriptProcessor(1024, 1, 2);
    const out = ctx.createMediaStreamDestination();
    let cur = null, pos = 0;
    sp.onaudioprocess = (e) => {
      const L = e.outputBuffer.getChannelData(0), R = e.outputBuffer.getChannelData(1);
      for (let i = 0; i < L.length; i++) {
        if (!cur || pos >= cur.length) { cur = q.shift() || null; pos = 0; if (cur) qn -= cur.length; }
        if (cur) { L[i] = cur[pos]; R[i] = cur[pos + 1]; pos += 2; } else { L[i] = 0; R[i] = 0; }
      }
    };
    const z = ctx.createConstantSource();
    z.connect(sp);
    z.start();
    sp.connect(out);
    const mute = ctx.createGain();
    mute.gain.value = 0;
    sp.connect(mute);
    mute.connect(realDest(ctx));
    post({ t: 'mic' });
    mic = out.stream;
    return mic;
  };
  const md = navigator.mediaDevices;
  if (md) {
    const gum = md.getUserMedia && md.getUserMedia.bind(md);
    md.getUserMedia = async (c) => {
      if (c && c.audio && !c.video) return micStream().clone();
      if (c && c.audio && gum) {
        const v = await gum({ video: c.video });
        for (const t of micStream().getAudioTracks()) v.addTrack(t.clone());
        return v;
      }
      if (gum) return gum(c);
      throw new DOMException('no device', 'NotFoundError');
    };
    const enumd = md.enumerateDevices && md.enumerateDevices.bind(md);
    md.enumerateDevices = async () => {
      const l = enumd ? await enumd().catch(() => []) : [];
      return [{ deviceId: 'rpd', groupId: 'rpd', kind: 'audioinput', label: 'rpd', toJSON() { return this; } }, ...l.filter((d) => d.kind !== 'audioinput')];
    };
  }

  // ---- Web MIDI: one input and one output, both "rpd"
  const port = (type, id) => {
    const p = { id, name: 'rpd', manufacturer: 'rpd', version: '1', type, state: 'connected', connection: 'open', onstatechange: null, _l: [],
      addEventListener(t, f) { if (t === 'midimessage') this._l.push(f); },
      removeEventListener(t, f) { this._l = this._l.filter((x) => x !== f); },
      open() { return Promise.resolve(this); }, close() { return Promise.resolve(this); } };
    return p;
  };
  const min = port('input', 'rpd-in');
  min.onmidimessage = null;
  const mout = port('output', 'rpd-out');
  mout.send = (d) => post({ t: 'midi', d: Array.from(d) });
  mout.clear = () => {};
  const access = { inputs: new Map([[min.id, min]]), outputs: new Map([[mout.id, mout]]), sysexEnabled: true, onstatechange: null,
    addEventListener() {}, removeEventListener() {} };
  Object.defineProperty(navigator, 'requestMIDIAccess', { configurable: true, value: () => Promise.resolve(access) });
  window.__rpdMidi = (bytes) => {
    const ev = { data: new Uint8Array(bytes), timeStamp: performance.now(), target: min, currentTarget: min };
    try { if (min.onmidimessage) min.onmidimessage(ev); } catch (e) { console.error(e); }
    for (const f of min._l) { try { f(ev); } catch (e) { console.error(e); } }
  };
})();
