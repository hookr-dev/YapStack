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
