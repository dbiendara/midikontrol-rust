import QtQuick
import Quickshell
import Quickshell.Io
import Quickshell.Services.Pipewire

Scope {
    id: audioModel

    signal defaultSinkSwitched(string sinkName, string displayLabel)

    // Fallback volume/mute state for virtual sources (e.g. easyeffects_source, Audio/Source/Virtual)
    // where Quickshell's PwNode.audio is null
    property var sourceStates: ({})

    // Ordered lists from ~/.config/midicontrol/config.json
    // - configuredHardwareOrder: upper knobs (type === "Sink", sorted by MIDI CC ID)
    // - configuredFaderOrder: lower faders (type === "VirtualSink" or "Source", sorted by MIDI CC ID)
    // - configuredSourceTargets: configured audio sources (type === "Source")
    // - virtualSinkMeta: map of sink_name -> { label, channels, outputs }
    property var configuredHardwareOrder: []
    property var configuredFaderOrder: []
    property var configuredSourceTargets: []
    property var configuredMonitorTargets: []
    property string primaryMonitorSink: ""
    property var virtualSinkMeta: ({})
    property var customLabels: ({})
    property var rawMappings: ({})
    property int configRevision: 0
    property int _lastDefaultSinkId: -1

    readonly property string midiConfigPath: {
        const home = Quickshell.env("HOME");
        return (home && home.length > 0 ? home : "/home/dennis") + "/.config/midicontrol/config.json";
    }

    // Multi-channel IEC958/AC3 surround sinks (e.g. a52:1 with device.routes=0) cause WirePlumber
    // to fallback-route Quickshell's PwNodePeakMonitor onto the default stereo sink.
    // Monitor those sinks directly via parec on `<sink_name>.monitor` instead.
    function needsParecPeakMonitor(node) {
        if (!node || !node.isSink) return false;
        const name = (node.name || "").toLowerCase();
        return name.indexOf("iec958-ac3") !== -1 || name.indexOf("surround-") !== -1;
    }

    function updateSourceState(name, volumeOpt, mutedOpt) {
        if (!name) return;
        const prev = audioModel.sourceStates[name] || { volume: 0.0, muted: false };
        const nextVol = (volumeOpt !== undefined && volumeOpt !== null) ? volumeOpt : prev.volume;
        const nextMuted = (mutedOpt !== undefined && mutedOpt !== null) ? mutedOpt : prev.muted;
        if (prev.volume === nextVol && prev.muted === nextMuted && audioModel.sourceStates[name]) return;
        const next = Object.assign({}, audioModel.sourceStates);
        next[name] = { volume: nextVol, muted: nextMuted };
        audioModel.sourceStates = next;
    }

    function parseMidiConfig(raw) {
        if (!raw || raw.trim().length === 0) return;
        try {
            const cfg = JSON.parse(raw);
            if (!cfg) return;

            const vMeta = {};
            const vList = Array.isArray(cfg.virtual_sinks) ? cfg.virtual_sinks : [];
            for (let i = 0; i < vList.length; i++) {
                const vs = vList[i];
                if (vs && vs.name) {
                    vMeta[String(vs.name)] = {
                        label: vs.label ? String(vs.label) : String(vs.name),
                        channels: vs.channels ? String(vs.channels) : "stereo",
                        outputs: Array.isArray(vs.outputs) ? vs.outputs : []
                    };
                }
            }

            const hwEntries = [];
            const faderEntries = [];
            const sourceTargets = [];
            const monitorTargets = [];
            let firstMonitorSink = "";
            const labelsMap = {};
            if (cfg.mappings) {
                const keys = Object.keys(cfg.mappings);
                for (let i = 0; i < keys.length; i++) {
                    const cc = parseInt(keys[i], 10);
                    const mapping = cfg.mappings[keys[i]];
                    if (!mapping) continue;
                    const targetStr = mapping.target ? String(mapping.target) : (mapping.type === "MonitorVolume" ? "mk_monitor" : "");
                    if (!targetStr) continue;
                    const entry = { cc: isNaN(cc) ? 9999 : cc, target: targetStr };
                    if (mapping.label && String(mapping.label).trim().length > 0) {
                        labelsMap[targetStr] = String(mapping.label).trim();
                    }
                    if (mapping.type === "Sink") {
                        hwEntries.push(entry);
                    } else if (mapping.type === "VirtualSink") {
                        faderEntries.push(entry);
                    } else if (mapping.type === "MonitorVolume") {
                        faderEntries.push(entry);
                        if (monitorTargets.indexOf(targetStr) === -1) {
                            monitorTargets.push(targetStr);
                        }
                        if (!labelsMap[targetStr]) {
                            labelsMap[targetStr] = "Monitor";
                        }
                    } else if (mapping.type === "MonitorSource") {
                        if (firstMonitorSink.length === 0 && mapping.monitor_sink && String(mapping.monitor_sink).trim().length > 0) {
                            firstMonitorSink = String(mapping.monitor_sink).trim();
                        }
                    } else if (mapping.type === "Source") {
                        faderEntries.push(entry);
                        if (sourceTargets.indexOf(targetStr) === -1) {
                            sourceTargets.push(targetStr);
                        }
                    }
                }
            }

            hwEntries.sort(function(a, b) { return a.cc - b.cc; });
            faderEntries.sort(function(a, b) { return a.cc - b.cc; });

            const hwOrdered = [];
            for (let j = 0; j < hwEntries.length; j++) hwOrdered.push(hwEntries[j].target);

            const faderOrdered = [];
            for (let j = 0; j < faderEntries.length; j++) faderOrdered.push(faderEntries[j].target);
            // Append any configured virtual sinks not yet mapped to a fader
            for (let j = 0; j < vList.length; j++) {
                const name = vList[j] && vList[j].name ? String(vList[j].name) : "";
                if (name.length > 0 && faderOrdered.indexOf(name) === -1) {
                    faderOrdered.push(name);
                }
            }

            audioModel.virtualSinkMeta = vMeta;
            audioModel.customLabels = labelsMap;
            audioModel.rawMappings = cfg.mappings || {};
            audioModel.configuredHardwareOrder = hwOrdered;
            audioModel.configuredFaderOrder = faderOrdered;
            audioModel.configuredSourceTargets = sourceTargets;
            audioModel.configuredMonitorTargets = monitorTargets;
            audioModel.primaryMonitorSink = firstMonitorSink;
            audioModel.configRevision += 1;
        } catch (e) {
            console.warn("midikontrol-osd: failed to parse config.json:", e);
        }
    }

    function isVirtualSinkName(nodeName) {
        if (!nodeName) return false;
        if (audioModel.virtualSinkMeta && audioModel.virtualSinkMeta[nodeName]) return true;
        return audioModel.configuredFaderOrder.indexOf(nodeName) !== -1
            && audioModel.configuredSourceTargets.indexOf(nodeName) === -1;
    }

    function isConfiguredSourceName(nodeName) {
        if (!nodeName) return false;
        for (let i = 0; i < audioModel.configuredSourceTargets.length; i++) {
            if (audioModel.matchesSinkTarget(nodeName, audioModel.configuredSourceTargets[i])) {
                return true;
            }
        }
        return false;
    }

    function customLabelForNodeName(nodeName) {
        if (!nodeName || !audioModel.customLabels) return "";
        if (audioModel.customLabels[nodeName]) return audioModel.customLabels[nodeName];
        const keys = Object.keys(audioModel.customLabels);
        for (let i = 0; i < keys.length; i++) {
            if (audioModel.matchesSinkTarget(nodeName, keys[i])) {
                return audioModel.customLabels[keys[i]];
            }
        }
        return "";
    }

    function sinkDisplayName(node, fallback) {
        const _rev = audioModel.configRevision;
        if (!node) return fallback || "";
        const name = node.name || "";
        const custom = audioModel.customLabelForNodeName(name);
        if (custom.length > 0) return custom;
        if (!node.isSink && name.toLowerCase().indexOf("easyeffects") !== -1) {
            return "Mikrofon";
        }
        const meta = audioModel.virtualSinkMeta[name];
        if (meta && meta.label && meta.label.length > 0) return meta.label;
        if (node.description && node.description.length > 0) return node.description;
        if (node.nickname && node.nickname.length > 0) return node.nickname;
        return name || (fallback || "");
    }

    function hardwareSinkLabelByName(targetName) {
        if (!targetName || targetName.length === 0) return "Standard (STD)";
        for (let i = 0; i < audioModel.hardwareSinks.length; i++) {
            const node = audioModel.hardwareSinks[i];
            if (node && audioModel.matchesSinkTarget(node.name, targetName)) {
                return audioModel.sinkDisplayName(node, targetName);
            }
        }
        return targetName;
    }

    function formatRouteTargets(targets) {
        if (!targets || targets.length === 0) return "Standard (STD)";
        const names = [];
        for (let i = 0; i < targets.length; i++) {
            names.push(audioModel.hardwareSinkLabelByName(targets[i]));
        }
        return names.join(" + ");
    }

    function nodeInTargetList(nodeName, targets) {
        if (!nodeName || !targets || targets.length === 0) return false;
        for (let i = 0; i < targets.length; i++) {
            if (audioModel.matchesSinkTarget(nodeName, targets[i])) return true;
        }
        return false;
    }

    function virtualSinkRouteTag(nodeName) {
        const _rev = audioModel.configRevision;
        const meta = audioModel.virtualSinkMeta[nodeName || ""];
        if (!meta || !meta.outputs || meta.outputs.length === 0) return "→ STD";
        if (meta.outputs.length === 1) return "→ " + audioModel.hardwareSinkLabelByName(meta.outputs[0]);
        if (meta.outputs.length === 2) {
            return "→ " + audioModel.hardwareSinkLabelByName(meta.outputs[0])
                + " + " + audioModel.hardwareSinkLabelByName(meta.outputs[1]);
        }
        return "→ " + meta.outputs.length + "× BUS";
    }

    function isSurroundVirtualSink(nodeName) {
        const _rev = audioModel.configRevision;
        const meta = audioModel.virtualSinkMeta[nodeName || ""];
        return !!(meta && meta.channels === "5.1");
    }

    function matchesSinkTarget(nodeName, target) {
        if (!nodeName || !target) return false;
        return nodeName === target || nodeName.indexOf(target) === 0 || target.indexOf(nodeName) === 0;
    }

    function orderIndexIn(node, orderList) {
        const nodeName = (node && node.name) ? node.name : "";
        for (let i = 0; i < orderList.length; i++) {
            if (audioModel.matchesSinkTarget(nodeName, orderList[i])) {
                return i;
            }
        }
        return 1000 + (node && node.id ? node.id : 0);
    }

    // Read midicontrol config.json to keep knobs & faders synced with nanoKONTROL2 order
    FileView {
        id: configWatcher
        path: audioModel.midiConfigPath
        watchChanges: true
        printErrors: false
        onFileChanged: reload()
        onLoaded: audioModel.parseMidiConfig(text())
    }

    // Top row: Hardware output sinks (nanoKONTROL2 upper knobs)
    readonly property var hardwareSinks: {
        const _rev = audioModel.configRevision;
        const result = [];
        const allNodes = Pipewire.nodes.values;
        for (let i = 0; i < allNodes.length; i++) {
            const node = allNodes[i];
            if (!node || !node.isSink || node.isStream || !node.audio) {
                continue;
            }
            const name = node.name || "";
            const nameLower = name.toLowerCase();
            if (nameLower.indexOf("easyeffects") !== -1 || nameLower === "stereo_to_5.1" || nameLower === "mk_monitor") {
                continue;
            }
            if (audioModel.isVirtualSinkName(name) || audioModel.configuredMonitorTargets.indexOf(name) !== -1) {
                continue;
            }
            result.push(node);
        }
        result.sort(function(a, b) {
            return audioModel.orderIndexIn(a, audioModel.configuredHardwareOrder)
                - audioModel.orderIndexIn(b, audioModel.configuredHardwareOrder);
        });
        return result;
    }

    // Bottom row: Configured Sources (e.g. Mikrofon) + Virtual mixer sinks (nanoKONTROL2 lower faders)
    readonly property var faderNodes: {
        const _rev = audioModel.configRevision;
        const result = [];
        const allNodes = Pipewire.nodes.values;
        for (let i = 0; i < allNodes.length; i++) {
            const node = allNodes[i];
            if (!node || node.isStream) {
                continue;
            }
            const name = node.name || "";
            if (node.isSink && node.audio && audioModel.isVirtualSinkName(name)) {
                result.push(node);
            } else if (!node.isSink && audioModel.isConfiguredSourceName(name)) {
                // Include even if node.audio is null (PipeWire Audio/Source/Virtual like easyeffects_source)
                result.push(node);
            }
        }
        result.sort(function(a, b) {
            return audioModel.orderIndexIn(a, audioModel.configuredFaderOrder)
                - audioModel.orderIndexIn(b, audioModel.configuredFaderOrder);
        });
        return result;
    }

    readonly property var fallbackSourceNodes: {
        const result = [];
        for (let i = 0; i < audioModel.faderNodes.length; i++) {
            const node = audioModel.faderNodes[i];
            if (node && !node.isSink && !node.audio && node.name) {
                result.push(node);
            }
        }
        return result;
    }

    readonly property var allTrackedSinks: {
        const combined = audioModel.hardwareSinks.concat(audioModel.faderNodes);
        const withAudio = [];
        for (let i = 0; i < combined.length; i++) {
            if (combined[i] && combined[i].audio) {
                withAudio.push(combined[i]);
            }
        }
        return withAudio;
    }

    readonly property var nativePeakMonitorNodes: {
        const result = [];
        for (let i = 0; i < audioModel.allTrackedSinks.length; i++) {
            const node = audioModel.allTrackedSinks[i];
            if (node && !audioModel.needsParecPeakMonitor(node)) {
                result.push(node);
            }
        }
        return result;
    }

    readonly property var parecPeakMonitorSinks: {
        const result = [];
        for (let i = 0; i < audioModel.allTrackedSinks.length; i++) {
            const node = audioModel.allTrackedSinks[i];
            if (node && audioModel.needsParecPeakMonitor(node)) {
                result.push(node);
            }
        }
        return result;
    }

    // Fixed 8-channel nanoKONTROL2 slots for upper Knobs (CC 16..23)
    readonly property var knobSlots: {
        const _rev = audioModel.configRevision;
        const hw = audioModel.hardwareSinks;
        const slots = [];
        for (let ch = 0; ch < 8; ch++) {
            const cc = 16 + ch;
            const mapping = audioModel.rawMappings ? (audioModel.rawMappings[String(cc)] || null) : null;
            let matchedNode = null;
            if (mapping && mapping.type === "Sink" && mapping.target) {
                for (let i = 0; i < hw.length; i++) {
                    if (hw[i] && audioModel.matchesSinkTarget(hw[i].name, mapping.target)) {
                        matchedNode = hw[i];
                        break;
                    }
                }
            }
            const cfgLabel = (mapping && mapping.label && String(mapping.label).trim().length > 0)
                ? String(mapping.label).trim()
                : "";
            slots.push({
                channel: ch + 1,
                cc: cc,
                mapping: mapping,
                node: matchedNode,
                configuredLabel: cfgLabel
            });
        }
        return slots;
    }

    // Fixed 8-channel nanoKONTROL2 slots for lower Faders (CC 0..7)
    readonly property var faderSlots: {
        const _rev = audioModel.configRevision;
        const faders = audioModel.faderNodes;
        const slots = [];
        for (let ch = 0; ch < 8; ch++) {
            const cc = ch;
            const mapping = audioModel.rawMappings ? (audioModel.rawMappings[String(cc)] || null) : null;
            let matchedNode = null;
            if (mapping) {
                const effTarget = mapping.target ? String(mapping.target) : (mapping.type === "MonitorVolume" ? "mk_monitor" : "");
                if (effTarget && (mapping.type === "VirtualSink" || mapping.type === "MonitorVolume")) {
                    for (let i = 0; i < faders.length; i++) {
                        if (faders[i] && faders[i].isSink && audioModel.matchesSinkTarget(faders[i].name, effTarget)) {
                            matchedNode = faders[i];
                            break;
                        }
                    }
                } else if (effTarget && mapping.type === "Source") {
                    for (let i = 0; i < faders.length; i++) {
                        if (faders[i] && !faders[i].isSink && audioModel.matchesSinkTarget(faders[i].name, effTarget)) {
                            matchedNode = faders[i];
                            break;
                        }
                    }
                }
            }
            let cfgLabel = "";
            if (mapping && mapping.label && String(mapping.label).trim().length > 0) {
                cfgLabel = String(mapping.label).trim();
            } else if (mapping && mapping.type === "MonitorVolume") {
                cfgLabel = "Monitor";
            } else if (mapping && mapping.type === "VirtualSink" && audioModel.virtualSinkMeta[mapping.target]) {
                cfgLabel = audioModel.virtualSinkMeta[mapping.target].label || "";
            }
            slots.push({
                channel: ch + 1,
                cc: cc,
                mapping: mapping,
                node: matchedNode,
                configuredLabel: cfgLabel
            });
        }
        return slots;
    }

    // Keep PipeWire node audio properties (volume, muted) actively tracked for both rows
    PwObjectTracker {
        objects: audioModel.allTrackedSinks
    }

    // Automatically notify shell whenever the PipeWire default sink changes
    Connections {
        target: Pipewire
        function onDefaultAudioSinkChanged() {
            const sink = Pipewire.defaultAudioSink;
            if (!sink) return;
            if (audioModel._lastDefaultSinkId === -1) {
                audioModel._lastDefaultSinkId = sink.id;
                return;
            }
            if (sink.id === audioModel._lastDefaultSinkId) return;
            audioModel._lastDefaultSinkId = sink.id;
            audioModel.defaultSinkSwitched(sink.name || "", audioModel.sinkDisplayName(sink, ""));
        }
    }
}
