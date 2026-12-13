#if canImport(JavaScriptCore)
import JavaScriptCore
import Testing
@testable import YapCore

/// Runs the page's own script under JavaScriptCore with the browser pieces stubbed: a clock the
/// test sets, an interval the test fires, and a getUserMedia that never resolves.
@MainActor
struct MicrophonePageTests {
    let context: JSContext

    init() throws {
        context = try #require(JSContext())
        context.exceptionHandler = { _, exception in Issue.record("JS: \(exception?.toString() ?? "?")") }
        context.evaluateScript("""
        var now = 0, intervals = [], posted = [];
        var performance = { now: function () { return now; } };
        var setInterval = function (f) { intervals.push(f); return intervals.length; };
        var clearInterval = function (id) { intervals[id - 1] = null; };
        var navigator = { mediaDevices: { getUserMedia: function () { return new Promise(function () {}); } } };
        var window = { webkit: { messageHandlers: { microphone: { postMessage: function (o) { posted.push(o); } } } } };
        function tick(t) { now = t; intervals.forEach(function (f) { if (f) f(); }); }
        function wakeLocks() { return posted.filter(function (o) { return o.type === 'wakeLock'; }).map(function (o) { return o.reason ? o.state + ' ' + o.reason : o.state; }); }
        function stops() { return posted.filter(function (o) { return o.type === 'stopped'; }).map(function (o) { return o.reason; }); }
        """)
        context.evaluateScript(MicrophonePage.script)
    }

    private func stops() -> [String] { context.evaluateScript("stops()").toArray() as? [String] ?? [] }

    @Test func deadManFiresOnceAtTheTimeout() {
        context.evaluateScript("var d = new DeadMan(3000); d.beat(1000);")
        #expect(context.evaluateScript("d.check(3999)").toBool() == false)
        #expect(context.evaluateScript("d.check(4000)").toBool() == true)
        #expect(context.evaluateScript("d.check(5000)").toBool() == false)
    }

    @Test func deadManNeverFiresBeforeTheFirstBeat() {
        context.evaluateScript("var d = new DeadMan(3000);")
        #expect(context.evaluateScript("d.check(100000)").toBool() == false)
    }

    @Test func thePageStopsItselfThreeSecondsAfterTheLastBeat() {
        context.evaluateScript("start(); tick(2999);")
        #expect(stops().isEmpty)
        context.evaluateScript("tick(3000);")
        #expect(stops() == ["heartbeat"])
        context.evaluateScript("tick(9000);")
        #expect(stops() == ["heartbeat"])
    }

    @Test func eachBeatPushesTheDeadlineBack() {
        context.evaluateScript("start(); now = 1000; beat(); now = 2000; beat(); tick(4999);")
        #expect(stops().isEmpty)
        context.evaluateScript("tick(5000);")
        #expect(stops() == ["heartbeat"])
    }

    @Test func aUserStopIsReportedOnceAndEndsTheWatch() {
        context.evaluateScript("start(); stop('user'); stop('user'); tick(10000);")
        #expect(stops() == ["user"])
    }

    /// Records through a stubbed audio graph, which `block(value)` feeds one filled block.
    private func startRecording() {
        context.evaluateScript("""
        var timers = [], processor = null;
        var setTimeout = function (f) { timers.push(f); };
        var btoa = function (s) { return s; };
        navigator.mediaDevices.getUserMedia = function () {
          return Promise.resolve({ getTracks: function () { return [{ stop: function () {} }]; }, getAudioTracks: function () { return []; } });
        };
        var AudioContext = function () {
          this.resume = this.close = function () { return Promise.resolve(); };
          this.createMediaStreamSource = function () { return { connect: function () {} }; };
          this.createScriptProcessor = function () { processor = { connect: function () {} }; return processor; };
        };
        function block(value) { if (processor.onaudioprocess) processor.onaudioprocess({ inputBuffer: { getChannelData: function () { return new Float32Array([value]); } } }); }
        function types() { return posted.map(function (o) { return o.type; }).filter(function (t) { return t === 'pcm' || t === 'stopped'; }); }
        start();
        """)
    }

    private func types() -> [String] { context.evaluateScript("types()").toArray() as? [String] ?? [] }

    @Test func aUserStopWaitsForTheBlockBeingFilled() {
        startRecording()
        context.evaluateScript("block(1); stop('user');")
        #expect(types() == ["pcm"])
        context.evaluateScript("block(2); block(3);")
        #expect(types() == ["pcm", "pcm", "stopped"])
        #expect(stops() == ["user"])
    }

    @Test func aUserStopClosesWithoutABlockWhenNoneArrives() {
        startRecording()
        context.evaluateScript("stop('user'); timers.forEach(function (f) { f(); }); block(1);")
        #expect(types() == ["stopped"])
        #expect(stops() == ["user"])
    }

    private func wakeLocks() -> [String] { context.evaluateScript("wakeLocks()").toArray() as? [String] ?? [] }

    @Test func withoutTheWakeLockAPIThePageSaysSoAndKeepsGoing() {
        context.evaluateScript("holdScreenAwake();")
        #expect(wakeLocks() == ["unavailable"])
        context.evaluateScript("start(); stop('user');")
        #expect(stops() == ["user"])
    }

    @Test func aRefusedWakeLockIsReportedWithItsReason() {
        context.evaluateScript("""
        navigator.wakeLock = { request: function () { return Promise.reject({ name: 'NotAllowedError', message: 'not here' }); } };
        holdScreenAwake();
        """)
        #expect(wakeLocks() == ["rejected NotAllowedError: not here"])
    }

    @Test func aGrantedWakeLockIsReleasedWhenThePageStops() {
        context.evaluateScript("""
        var released = 0;
        navigator.wakeLock = { request: function () {
          var onRelease = null;
          return Promise.resolve({
            addEventListener: function (type, f) { onRelease = f; },
            release: function () { released += 1; if (onRelease) onRelease(); return Promise.resolve(); }
          });
        } };
        holdScreenAwake();
        """)
        #expect(wakeLocks() == ["granted"])
        context.evaluateScript("stop('user');")
        #expect(context.evaluateScript("released").toInt32() == 1)
        #expect(wakeLocks() == ["granted", "released"])
    }

    @Test func aWakeLockGrantedAfterStopIsReleasedAtOnce() {
        context.evaluateScript("""
        var released = 0;
        navigator.wakeLock = { request: function () {
          return Promise.resolve({
            addEventListener: function () {},
            release: function () { released += 1; return Promise.resolve(); }
          });
        } };
        holdScreenAwake();
        stop('user');
        """)
        #expect(context.evaluateScript("released").toInt32() == 1)
        #expect(wakeLocks() == ["granted"])
        #expect(stops() == ["user"])
    }

    @Test func theTimeoutIsThreeSeconds() {
        #expect(MicrophonePage.deadManTimeoutMs == 3_000)
        #expect(MicrophonePage.beatInterval == .seconds(1))
    }
}
#endif
