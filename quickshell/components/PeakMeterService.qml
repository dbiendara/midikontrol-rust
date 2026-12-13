pragma ComponentBehavior: Bound
import QtQuick
import Quickshell
import Quickshell.Io
import Quickshell.Services.Pipewire

Scope {
    id: peakService

    required property var audio
    required property bool osdVisible
    required property bool outputPeaksActive

    // Live audio peak levels, slow studio peak-hold levels, and playing flags per sink/source node.id
    property var sinkPeaks: ({})
    property var sinkPeakHolds: ({})
    property var sinkPlaying: ({})

    function setSinkPeak(nodeId, value) {
        if (nodeId < 0) return;
        if ((peakService.sinkPeaks[nodeId] || 0.0) === value) return;
        const next = Object.assign({}, peakService.sinkPeaks);
        next[nodeId] = value;
        peakService.sinkPeaks = next;
    }

    function setSinkPeakHold(nodeId, value) {
        if (nodeId < 0) return;
        if ((peakService.sinkPeakHolds[nodeId] || 0.0) === value) return;
        const next = Object.assign({}, peakService.sinkPeakHolds);
        next[nodeId] = value;
        peakService.sinkPeakHolds = next;
    }

    function setSinkPlaying(nodeId, playing) {
        if (nodeId < 0) return;
        if (!!peakService.sinkPlaying[nodeId] === playing) return;
        const next = Object.assign({}, peakService.sinkPlaying);
        next[nodeId] = playing;
        peakService.sinkPlaying = next;
    }

    // Build a parec peak-meter helper wrapped in Python with PR_SET_PDEATHSIG so no orphan parec survives
    function buildParecCommand(device, channels, streamName) {
        const ch = Math.max(1, channels | 0);
        const script =
            "import ctypes, signal, struct, subprocess, sys\n" +
            "def pdeath():\n" +
            "    try:\n" +
            "        ctypes.CDLL('libc.so.6').prctl(1, signal.SIGTERM)\n" +
            "    except Exception:\n" +
            "        pass\n" +
            "dev = sys.argv[1]\n" +
            "ch = int(sys.argv[2])\n" +
            "stream_name = sys.argv[3]\n" +
            "p = subprocess.Popen(['parec', '--device=' + dev, '--format=float32le', '--channels=' + str(ch), '--rate=8000', '--latency-msec=30', '--process-time-msec=20', '--client-name=midikontrol-osd', '--stream-name=' + stream_name], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, preexec_fn=pdeath)\n" +
            "def stop(*_):\n" +
            "    try: p.terminate()\n" +
            "    except Exception: pass\n" +
            "    sys.exit(0)\n" +
            "signal.signal(signal.SIGTERM, stop)\n" +
            "signal.signal(signal.SIGINT, stop)\n" +
            "chunk = 256 * ch * 4\n" +
            "try:\n" +
            "    while True:\n" +
            "        data = p.stdout.read(chunk)\n" +
            "        if not data or len(data) < 4: break\n" +
            "        n = len(data) // 4\n" +
            "        vals = struct.unpack('<' + str(n) + 'f', data[:n*4])\n" +
            "        pk = max(abs(v) for v in vals)\n" +
            "        sys.stdout.write(f'{pk:.6f}\\n')\n" +
            "        sys.stdout.flush()\n" +
            "finally:\n" +
            "    try: p.terminate()\n" +
            "    except Exception: pass\n";
        return ["python3", "-u", "-c", script, device, String(ch), streamName];
    }

    // Single shared peak monitor per native sink/source:
    // - Output sinks & virtual sinks stay live while either the OSD or the desktop widget is active
    // - Input sources (microphones) are only monitored while the short OSD overlay is visible
    // - Multi-channel IEC958/AC3 surround sinks use parecPeakMonitorSinks below so WirePlumber
    //   cannot fallback-route them onto the default stereo sink.
    Variants {
        model: peakService.audio.nativePeakMonitorNodes

        Scope {
            id: monitorHolder
            required property var modelData
            readonly property int nodeId: modelData ? modelData.id : -1
            readonly property bool monitorActive: (modelData && modelData.isSink)
                ? peakService.outputPeaksActive
                : peakService.osdVisible

            PeakBallistics {
                id: nativeBallistics
                active: monitorHolder.monitorActive
                onPeakUpdated: value => peakService.setSinkPeak(monitorHolder.nodeId, value)
                onPeakHoldUpdated: value => peakService.setSinkPeakHold(monitorHolder.nodeId, value)
                onPlayingChanged: playing => peakService.setSinkPlaying(monitorHolder.nodeId, playing)
            }

            PwNodePeakMonitor {
                node: monitorHolder.modelData
                enabled: monitorHolder.monitorActive
                onPeakChanged: nativeBallistics.ingestLinearPeak(peak)
            }
        }
    }

    // Dedicated parec peak monitor for multi-channel IEC958/AC3 surround sinks (e.g. 5.1)
    // where WirePlumber otherwise fallback-routes PwNodePeakMonitor onto the default stereo sink.
    Variants {
        model: peakService.audio.parecPeakMonitorSinks

        Scope {
            id: surroundPoller
            required property var modelData
            readonly property int nodeId: modelData ? modelData.id : -1
            readonly property string sinkName: (modelData && modelData.name) ? modelData.name : ""
            readonly property bool monitorActive: peakService.outputPeaksActive && sinkName.length > 0

            Component.onDestruction: {
                surroundPeakProc.running = false;
            }

            PeakBallistics {
                id: surroundBallistics
                active: surroundPoller.monitorActive
                onPeakUpdated: value => peakService.setSinkPeak(surroundPoller.nodeId, value)
                onPeakHoldUpdated: value => peakService.setSinkPeakHold(surroundPoller.nodeId, value)
                onPlayingChanged: playing => peakService.setSinkPlaying(surroundPoller.nodeId, playing)
            }

            Process {
                id: surroundPeakProc
                running: surroundPoller.monitorActive
                command: peakService.buildParecCommand(surroundPoller.sinkName + ".monitor", 6, "peak-meter-51")
                onExited: surroundBallistics.clearLiveSignal()
                stdout: SplitParser {
                    onRead: data => {
                        if (!surroundPoller.monitorActive) return;
                        const p = parseFloat(data);
                        if (isNaN(p)) return;
                        surroundBallistics.ingestLinearPeak(p);
                    }
                }
            }
        }
    }

    // Poll volume/mute via pactl and stream live peak levels via parec for virtual sources
    // without PwNode.audio (e.g. easyeffects_source, media.class=Audio/Source/Virtual),
    // where Quickshell's PwNodePeakMonitor does not attach.
    Variants {
        model: peakService.audio.fallbackSourceNodes

        Scope {
            id: srcPoller
            required property var modelData
            readonly property int nodeId: modelData ? modelData.id : -1
            readonly property string sourceName: (modelData && modelData.name) ? modelData.name : ""

            Component.onCompleted: {
                if (sourceName.length > 0) {
                    pactlProc.running = true;
                }
            }

            Component.onDestruction: {
                srcPeakProc.running = false;
            }

            PeakBallistics {
                id: srcBallistics
                active: peakService.osdVisible
                onPeakUpdated: value => peakService.setSinkPeak(srcPoller.nodeId, value)
                onPeakHoldUpdated: value => peakService.setSinkPeakHold(srcPoller.nodeId, value)
                onPlayingChanged: playing => peakService.setSinkPlaying(srcPoller.nodeId, playing)
            }

            Process {
                id: pactlProc
                command: ["sh", "-c", "pactl get-source-volume \"$1\" && pactl get-source-mute \"$1\"", "_", srcPoller.sourceName]
                running: false
                stdout: StdioCollector {
                    onStreamFinished: {
                        const txt = text || "";
                        const volMatch = txt.match(/(\d+)%/);
                        const vol = volMatch ? (parseInt(volMatch[1], 10) / 100.0) : null;
                        const mutedMatch = /(?:Mute|Stumm):\s*(yes|ja|no|nein)/i.exec(txt);
                        const muted = mutedMatch ? /^(yes|ja)$/i.test(mutedMatch[1]) : null;
                        peakService.audio.updateSourceState(srcPoller.sourceName, vol, muted);
                    }
                }
            }

            Process {
                id: srcPeakProc
                running: peakService.osdVisible && srcPoller.sourceName.length > 0
                command: peakService.buildParecCommand(srcPoller.sourceName, 1, "peak-meter")
                stdout: SplitParser {
                    onRead: data => {
                        if (!peakService.osdVisible) return;
                        const p = parseFloat(data);
                        if (isNaN(p)) return;
                        srcBallistics.ingestLinearPeak(p);
                    }
                }
            }

            Connections {
                target: peakService
                function onOsdVisibleChanged() {
                    if (peakService.osdVisible) {
                        if (!pactlProc.running && srcPoller.sourceName.length > 0) {
                            pactlProc.running = true;
                        }
                    }
                }
            }
        }
    }
}
