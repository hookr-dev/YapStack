import Foundation

/// The page an offscreen web view loads to record the microphone where native capture isn't
/// allowed. It streams mono Float32 blocks to the `microphone` message handler and stops itself
/// when its host stops sending `beat()`, so a suspended or killed host can't leave the
/// microphone open.
///
/// Calls from the host: `start()`, `beat()`, `stop('user')`.
/// Messages to the host: `{type: 'started', sampleRate}`, `{type: 'pcm', b64}` (Float32 LE),
/// `{type: 'stopped', reason}`, `{type: 'error', stage, name, message}`,
/// `{type: 'wakeLock', state, reason}`.
///
/// While it records, the page asks for a screen wake lock, so the phone may stay awake while the
/// user dictates. iOS decides whether a keyboard's web view gets one; the page only reports the
/// answer (`granted`, `rejected` with a reason, `unavailable`, `released`) and records either way.
public enum MicrophonePage {
    public static let handlerName = "microphone"
    /// The host beats this often.
    public static let beatInterval: Duration = .seconds(1)
    /// The page stops after this long without a beat.
    public static let deadManTimeoutMs = 3_000
    static let checkIntervalMs = 250
    static let lastBlockTimeoutMs = 250

    /// Pure, so it can be tested on its own: `check(now)` is true once, the first time `now` is
    /// `timeoutMs` past the last beat.
    public static let deadManScript = #"""
    function DeadMan(timeoutMs) { this.timeoutMs = timeoutMs; this.last = null; this.fired = false; }
    DeadMan.prototype.beat = function (now) { if (!this.fired) this.last = now; };
    DeadMan.prototype.check = function (now) {
      if (this.fired || this.last === null || now - this.last < this.timeoutMs) return false;
      this.fired = true;
      return true;
    };
    """#

    public static let script = deadManScript + #"""
    const post = (o) => window.webkit.messageHandlers.\#(handlerName).postMessage(o);
    const deadMan = new DeadMan(\#(deadManTimeoutMs));
    let stream = null, ctx = null, proc = null, watch = null, wakeLock = null, stopping = false, stopped = false;
    function b64(buffer) {
      const bytes = new Uint8Array(buffer); let s = '';
      for (let i = 0; i < bytes.length; i += 0x8000) s += String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000));
      return btoa(s);
    }
    function beat() { deadMan.beat(performance.now()); }
    async function holdScreenAwake() {
      if (!navigator.wakeLock || !navigator.wakeLock.request) { post({type: 'wakeLock', state: 'unavailable'}); return; }
      let lock;
      try {
        lock = await navigator.wakeLock.request('screen');
      } catch (e) {
        post({type: 'wakeLock', state: 'rejected', reason: e.name + ': ' + e.message});
        return;
      }
      lock.addEventListener('release', () => post({type: 'wakeLock', state: 'released'}));
      post({type: 'wakeLock', state: 'granted'});
      if (stopped) { lock.release().catch(() => {}); return; }
      wakeLock = lock;
    }
    // On the user's Stop, the block being filled still holds their last words. It arrives within
    // 4096 frames (85 ms at 48 kHz); the timer covers a graph that stopped running.
    function stop(reason) {
      if (reason !== 'user' || !proc) { closeMicrophone(reason); return; }
      if (stopping) return;
      stopping = true;
      setTimeout(() => closeMicrophone(reason), \#(lastBlockTimeoutMs));
    }
    function closeMicrophone(reason) {
      if (stopped) return;
      stopped = true;
      if (watch !== null) clearInterval(watch);
      if (wakeLock) wakeLock.release().catch(() => {});
      if (proc) proc.onaudioprocess = null;
      if (stream) stream.getTracks().forEach((t) => t.stop());
      if (ctx) ctx.close().catch(() => {});
      post({type: 'stopped', reason});
    }
    async function start() {
      beat();
      watch = setInterval(() => { if (deadMan.check(performance.now())) stop('heartbeat'); }, \#(checkIntervalMs));
      try {
        stream = await navigator.mediaDevices.getUserMedia({audio: true});
      } catch (e) {
        post({type: 'error', stage: 'getUserMedia', name: e.name, message: e.message});
        stop('error');
        return;
      }
      if (stopped) { stream.getTracks().forEach((t) => t.stop()); return; }
      try {
        ctx = new AudioContext();
        try { await ctx.resume(); } catch (e) {}
        const source = ctx.createMediaStreamSource(stream);
        proc = ctx.createScriptProcessor(4096, 1, 1);
        proc.onaudioprocess = (ev) => {
          if (stopped) return;
          post({type: 'pcm', b64: b64(new Float32Array(ev.inputBuffer.getChannelData(0)).buffer)});
          if (stopping) closeMicrophone('user');
        };
        source.connect(proc);
        proc.connect(ctx.destination);
      } catch (e) {
        post({type: 'error', stage: 'AudioContext', name: e.name, message: e.message});
        stop('error');
        return;
      }
      const track = stream.getAudioTracks()[0];
      if (track) track.onended = () => stop('ended');
      post({type: 'started', sampleRate: ctx.sampleRate});
      holdScreenAwake();
    }
    """#

    public static let html = """
    <!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width"></head>
    <body><script>
    \(script)
    </script></body></html>
    """

    /// getUserMedia needs a secure context; a loaded string gets one from this base URL. Nothing
    /// is fetched from it.
    public static let baseURL = URL(string: "https://localhost/")!
}
