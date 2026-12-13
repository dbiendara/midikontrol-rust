import QtQuick
import Quickshell

// Dual-layer studio VU ballistics with IEC 60268-18 dBFS logarithmic scaling:
// - Front (live): fast attack + snappy falloff (~0.44s full-scale) following live beats
// - Back (peak-hold): holds peak for 450ms, then glides down smoothly (~2.2s full-scale)
Scope {
    id: ballistics

    property bool active: false
    property real targetPeak: 0.0
    property real smoothedPeak: 0.0
    property real peakHold: 0.0
    property double peakHoldUntil: 0
    property double lastSampleTime: 0

    signal peakUpdated(real value)
    signal peakHoldUpdated(real value)
    signal playingChanged(bool playing)

    // Convert linear PipeWire peak amplitude [0..1+] to a perceptual IEC 60268-18 dB meter scale [0..1].
    // Gives quiet signals (-50..-20 dB) clear visibility while expanding the musical range (-20..0 dB)
    // so normal music dynamically dances in green/yellow and only true peaks (> -2 dB) hit red.
    function peakToVisual(p) {
        if (isNaN(p) || p <= 0.0005) return 0.0;
        const db = 20.0 * Math.log(p) / Math.LN10;
        let visual = 0.0;
        if (db < -60.0) {
            visual = 0.0;
        } else if (db < -50.0) {
            visual = (db + 60.0) * 0.0025;
        } else if (db < -40.0) {
            visual = 0.025 + (db + 50.0) * 0.005;
        } else if (db < -30.0) {
            visual = 0.075 + (db + 40.0) * 0.0075;
        } else if (db < -20.0) {
            visual = 0.150 + (db + 30.0) * 0.015;
        } else {
            visual = 0.300 + (db + 20.0) * 0.035;
        }
        return Math.max(0.0, Math.min(1.0, visual));
    }

    function ingestLinearPeak(rawPeak) {
        if (!ballistics.active) return;
        const p = isNaN(rawPeak) ? 0.0 : rawPeak;
        const visual = ballistics.peakToVisual(p);
        const now = Date.now();
        ballistics.lastSampleTime = now;
        ballistics.targetPeak = visual;
        if (visual > ballistics.smoothedPeak) {
            // Fast live attack so transients punch immediately
            ballistics.smoothedPeak = ballistics.smoothedPeak + (visual - ballistics.smoothedPeak) * 0.78;
            ballistics.peakUpdated(ballistics.smoothedPeak);
        }
        if (visual >= ballistics.peakHold) {
            ballistics.peakHold = visual;
            ballistics.peakHoldUntil = now + 450;
            ballistics.peakHoldUpdated(visual);
        }
        if (visual > 0.02) {
            ballistics.playingChanged(true);
            holdTimer.restart();
        }
    }

    function clearLiveSignal() {
        ballistics.targetPeak = 0.0;
        ballistics.playingChanged(false);
    }

    function reset() {
        holdTimer.stop();
        ballistics.targetPeak = 0.0;
        ballistics.smoothedPeak = 0.0;
        ballistics.peakHold = 0.0;
        ballistics.peakHoldUntil = 0;
        ballistics.playingChanged(false);
        ballistics.peakUpdated(0.0);
        ballistics.peakHoldUpdated(0.0);
    }

    onActiveChanged: {
        if (!active) {
            ballistics.reset();
        }
    }

    Component.onDestruction: {
        decayTimer.stop();
        ballistics.reset();
    }

    Timer {
        id: decayTimer
        interval: 33
        repeat: true
        running: ballistics.active
            && (ballistics.smoothedPeak > 0.003 || ballistics.targetPeak > 0.003 || ballistics.peakHold > 0.003)
        onTriggered: {
            const now = Date.now();
            if (ballistics.targetPeak > 0.0 && (now - ballistics.lastSampleTime) > 90) {
                ballistics.targetPeak = 0.0;
            }
            const cur = ballistics.smoothedPeak;
            const tgt = ballistics.targetPeak;
            let next = cur;
            if (tgt > cur) {
                next = cur + (tgt - cur) * 0.70;
            } else {
                next = Math.max(tgt, cur - 0.075);
            }
            if (next < 0.003 && tgt < 0.003) {
                next = 0.0;
            }
            ballistics.smoothedPeak = next;
            ballistics.peakUpdated(next);

            let nextHold = ballistics.peakHold;
            if (next > nextHold) {
                nextHold = next;
                ballistics.peakHoldUntil = now + 450;
            } else if (now >= ballistics.peakHoldUntil) {
                nextHold = Math.max(next, nextHold - 0.015);
            }
            if (nextHold < 0.003 && next < 0.003) {
                nextHold = 0.0;
            }
            ballistics.peakHold = nextHold;
            ballistics.peakHoldUpdated(nextHold);
        }
    }

    Timer {
        id: holdTimer
        interval: 700
        repeat: false
        onTriggered: {
            ballistics.targetPeak = 0.0;
            ballistics.playingChanged(false);
        }
    }
}
