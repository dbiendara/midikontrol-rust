import QtQuick
import QtQuick.Layouts
import Quickshell
import Quickshell.Io
import Quickshell.Services.Pipewire
import Quickshell.Wayland

ShellRoot {
    id: root

    // GlobalThemes-reactive palette (follows ~/scripts/GlobalThemes/.active_theme, fallback: Voxtype blue)
    readonly property color defaultAccentColor: Qt.rgba(0.40, 0.78, 1.00, 1.0)
    property string activeThemeId: ""
    property color themeAccent: defaultAccentColor
    property string themeBgOverride: ""
    property string themeBorderOverride: ""
    property string themeSecondaryOverride: ""
    property string themeMuteOverride: ""
    property string themeTextOverride: ""
    property string themeMutedTextOverride: ""

    readonly property color accentColor: themeAccent
    readonly property color streamingColor: themeSecondaryOverride.length > 0
        ? themeSecondaryOverride
        : Qt.rgba(accentColor.r * 0.85, accentColor.g * 0.85, accentColor.b * 0.85, 0.85)
    readonly property color bgColor: themeBgOverride.length > 0
        ? themeBgOverride
        : Qt.rgba(
            0.08 + accentColor.r * 0.06,
            0.08 + accentColor.g * 0.06,
            0.10 + accentColor.b * 0.06,
            0.92
        )
    readonly property color borderColor: themeBorderOverride.length > 0
        ? themeBorderOverride
        : Qt.rgba(accentColor.r, accentColor.g, accentColor.b, 0.26)
    readonly property color muteColor: themeMuteOverride.length > 0 ? themeMuteOverride : "#e06c75"
    readonly property color activeGreen: Qt.rgba(0.30, 0.85, 0.45, 1.0)
    readonly property color activeMid: Qt.rgba(0.95, 0.80, 0.30, 1.0)
    readonly property color activeHigh: Qt.rgba(0.95, 0.35, 0.30, 1.0)
    readonly property color textColor: themeTextOverride.length > 0 ? themeTextOverride : "#dcdfe4"
    readonly property color mutedTextColor: themeMutedTextOverride.length > 0 ? themeMutedTextOverride : "#abb2bf"
    readonly property color peakCapColor: "#FCFBF8"

    function withAlpha(c, alpha) {
        return Qt.rgba(c.r, c.g, c.b, alpha);
    }

    // Whether the OSD is currently requested to be visible (drives fade in/out)
    property bool osdVisible: false
    // Persistent click-through desktop widget on the wallpaper (WlrLayer.Bottom, primary screen, bottom-left)
    property bool desktopWidgetEnabled: true
    property string primaryScreenName: ""
    readonly property var primaryScreen: {
        const screens = Quickshell.screens;
        if (!screens || screens.length === 0) return null;
        if (root.primaryScreenName.length > 0) {
            for (let i = 0; i < screens.length; i++) {
                if (screens[i] && screens[i].name === root.primaryScreenName) {
                    return screens[i];
                }
            }
        }
        // Fallback: widest landscape screen, otherwise first screen
        let best = screens[0];
        for (let i = 1; i < screens.length; i++) {
            const s = screens[i];
            if (s && (!best || (s.width > s.height && (best.width <= best.height || s.width > best.width)))) {
                best = s;
            }
        }
        return best;
    }
    readonly property bool outputPeaksActive: root.osdVisible || (root.desktopWidgetEnabled && root.primaryScreen !== null)

    property string activeKind: "sink"
    property string activeTarget: ""
    property string activeLabel: ""
    property var activeRouteTargets: []
    property int activePercent: -1
    property bool activeMonitor: false
    property bool _triggerInitialized: false
    property double _lastTriggerTs: 0
    property int _lastDefaultSinkId: -1

    // Live audio peak levels and playing flags per sink node.id (populated only while OSD is visible)
    property var sinkPeaks: ({})
    property var sinkPlaying: ({})
    // Fallback volume/mute state for virtual sources (e.g. easyeffects_source, Audio/Source/Virtual)
    // where Quickshell's PwNode.audio is null
    property var sourceStates: ({})

    // Ordered lists from ~/.config/midicontrol/config.json
    // - configuredHardwareOrder: upper knobs (type === "Sink", sorted by MIDI CC ID)
    // - configuredFaderOrder: lower faders (type === "VirtualSink" or "Source", sorted by MIDI CC ID)
    // - configuredSourceTargets: configured audio sources (type === "Source")
    // - virtualSinkMeta: map of sink_name -> { label, outputs }
    property var configuredHardwareOrder: []
    property var configuredFaderOrder: []
    property var configuredSourceTargets: []
    property var configuredMonitorTargets: []
    property string primaryMonitorSink: ""
    property var virtualSinkMeta: ({})
    property var customLabels: ({})
    property var rawMappings: ({})
    property int configRevision: 0

    readonly property string triggerFilePath: {
        const xdg = Quickshell.env("XDG_RUNTIME_DIR");
        const base = (xdg && xdg.length > 0) ? xdg : "/tmp";
        return base + "/midikontrol-osd/trigger.json";
    }

    readonly property string midiConfigPath: {
        const home = Quickshell.env("HOME");
        return (home && home.length > 0 ? home : "/home/dennis") + "/.config/midicontrol/config.json";
    }

    readonly property string globalThemesDir: {
        const home = Quickshell.env("HOME");
        return (home && home.length > 0 ? home : "/home/dennis") + "/scripts/GlobalThemes";
    }

    function parseGlobalTheme(raw) {
        if (!raw || raw.trim().length === 0) return;
        try {
            const theme = JSON.parse(raw);
            if (!theme) return;
            const accent = (theme.osd_accent && String(theme.osd_accent).trim().length > 0)
                ? String(theme.osd_accent).trim()
                : ((theme.icon_color && String(theme.icon_color).trim().length > 0)
                    ? String(theme.icon_color).trim()
                    : "");
            root.themeAccent = accent.length > 0 ? accent : root.defaultAccentColor;
            root.themeBgOverride = theme.osd_bg ? String(theme.osd_bg).trim() : "";
            root.themeBorderOverride = theme.osd_border ? String(theme.osd_border).trim() : "";
            root.themeSecondaryOverride = theme.osd_secondary ? String(theme.osd_secondary).trim() : "";
            root.themeMuteOverride = theme.osd_mute ? String(theme.osd_mute).trim() : "";
            root.themeTextOverride = theme.osd_text ? String(theme.osd_text).trim() : "";
            root.themeMutedTextOverride = theme.osd_muted_text ? String(theme.osd_muted_text).trim() : "";
        } catch (e) {
            console.warn("midikontrol-osd: failed to parse GlobalTheme JSON:", e);
        }
    }

    function setSinkPeak(nodeId, value) {
        const next = Object.assign({}, root.sinkPeaks);
        next[nodeId] = value;
        root.sinkPeaks = next;
    }

    function setSinkPlaying(nodeId, playing) {
        if (!!root.sinkPlaying[nodeId] === playing) return;
        const next = Object.assign({}, root.sinkPlaying);
        next[nodeId] = playing;
        root.sinkPlaying = next;
    }

    function updateSourceState(name, volumeOpt, mutedOpt) {
        if (!name) return;
        const prev = root.sourceStates[name] || { volume: 0.0, muted: false };
        const nextVol = (volumeOpt !== undefined && volumeOpt !== null) ? volumeOpt : prev.volume;
        const nextMuted = (mutedOpt !== undefined && mutedOpt !== null) ? mutedOpt : prev.muted;
        if (prev.volume === nextVol && prev.muted === nextMuted && root.sourceStates[name]) return;
        const next = Object.assign({}, root.sourceStates);
        next[name] = { volume: nextVol, muted: nextMuted };
        root.sourceStates = next;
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

            root.virtualSinkMeta = vMeta;
            root.customLabels = labelsMap;
            root.rawMappings = cfg.mappings || {};
            root.configuredHardwareOrder = hwOrdered;
            root.configuredFaderOrder = faderOrdered;
            root.configuredSourceTargets = sourceTargets;
            root.configuredMonitorTargets = monitorTargets;
            root.primaryMonitorSink = firstMonitorSink;
            root.configRevision += 1;
        } catch (e) {
            console.warn("midikontrol-osd: failed to parse config.json:", e);
        }
    }

    function isVirtualSinkName(nodeName) {
        if (!nodeName) return false;
        if (root.virtualSinkMeta && root.virtualSinkMeta[nodeName]) return true;
        return root.configuredFaderOrder.indexOf(nodeName) !== -1
            && root.configuredSourceTargets.indexOf(nodeName) === -1;
    }

    function isConfiguredSourceName(nodeName) {
        if (!nodeName) return false;
        for (let i = 0; i < root.configuredSourceTargets.length; i++) {
            if (root.matchesSinkTarget(nodeName, root.configuredSourceTargets[i])) {
                return true;
            }
        }
        return false;
    }

    function customLabelForNodeName(nodeName) {
        if (!nodeName || !root.customLabels) return "";
        if (root.customLabels[nodeName]) return root.customLabels[nodeName];
        const keys = Object.keys(root.customLabels);
        for (let i = 0; i < keys.length; i++) {
            if (root.matchesSinkTarget(nodeName, keys[i])) {
                return root.customLabels[keys[i]];
            }
        }
        return "";
    }

    function sinkDisplayName(node, fallback) {
        const _rev = root.configRevision;
        if (!node) return fallback || "";
        const name = node.name || "";
        const custom = root.customLabelForNodeName(name);
        if (custom.length > 0) return custom;
        if (!node.isSink && name.toLowerCase().indexOf("easyeffects") !== -1) {
            return "Mikrofon";
        }
        const meta = root.virtualSinkMeta[name];
        if (meta && meta.label && meta.label.length > 0) return meta.label;
        if (node.description && node.description.length > 0) return node.description;
        if (node.nickname && node.nickname.length > 0) return node.nickname;
        return name || (fallback || "");
    }

    function hardwareSinkLabelByName(targetName) {
        if (!targetName || targetName.length === 0) return "Standard (STD)";
        for (let i = 0; i < root.hardwareSinks.length; i++) {
            const node = root.hardwareSinks[i];
            if (node && root.matchesSinkTarget(node.name, targetName)) {
                return root.sinkDisplayName(node, targetName);
            }
        }
        return targetName;
    }

    function formatRouteTargets(targets) {
        if (!targets || targets.length === 0) return "Standard (STD)";
        const names = [];
        for (let i = 0; i < targets.length; i++) {
            names.push(root.hardwareSinkLabelByName(targets[i]));
        }
        return names.join(" + ");
    }

    function nodeInTargetList(nodeName, targets) {
        if (!nodeName || !targets || targets.length === 0) return false;
        for (let i = 0; i < targets.length; i++) {
            if (root.matchesSinkTarget(nodeName, targets[i])) return true;
        }
        return false;
    }

    function virtualSinkRouteTag(nodeName) {
        const _rev = root.configRevision;
        const meta = root.virtualSinkMeta[nodeName || ""];
        if (!meta || !meta.outputs || meta.outputs.length === 0) return "→ STD";
        if (meta.outputs.length === 1) return "→ " + root.hardwareSinkLabelByName(meta.outputs[0]);
        if (meta.outputs.length === 2) {
            return "→ " + root.hardwareSinkLabelByName(meta.outputs[0])
                + " + " + root.hardwareSinkLabelByName(meta.outputs[1]);
        }
        return "→ " + meta.outputs.length + "× BUS";
    }

    function isSurroundVirtualSink(nodeName) {
        const _rev = root.configRevision;
        const meta = root.virtualSinkMeta[nodeName || ""];
        return !!(meta && meta.channels === "5.1");
    }

    function matchesSinkTarget(nodeName, target) {
        if (!nodeName || !target) return false;
        return nodeName === target || nodeName.indexOf(target) === 0 || target.indexOf(nodeName) === 0;
    }

    function orderIndexIn(node, orderList) {
        const nodeName = (node && node.name) ? node.name : "";
        for (let i = 0; i < orderList.length; i++) {
            if (root.matchesSinkTarget(nodeName, orderList[i])) {
                return i;
            }
        }
        return 1000 + (node && node.id ? node.id : 0);
    }

    // Read midicontrol config.json to keep knobs & faders synced with nanoKONTROL2 order
    FileView {
        id: configWatcher
        path: root.midiConfigPath
        watchChanges: true
        printErrors: false
        onFileChanged: reload()
        onLoaded: root.parseMidiConfig(text())
    }

    // Watch GlobalThemes active theme marker and load the corresponding theme JSON live
    FileView {
        id: activeThemeWatcher
        path: root.globalThemesDir + "/.active_theme"
        watchChanges: true
        printErrors: false
        onFileChanged: reload()
        onLoaded: {
            const id = (text() || "").trim();
            if (id.length === 0) return;
            if (root.activeThemeId === id) {
                themeJsonWatcher.reload();
            } else {
                root.activeThemeId = id;
            }
        }
    }

    FileView {
        id: themeJsonWatcher
        path: root.activeThemeId.length > 0
            ? (root.globalThemesDir + "/themes/" + root.activeThemeId + ".json")
            : ""
        watchChanges: true
        printErrors: false
        onFileChanged: reload()
        onLoaded: root.parseGlobalTheme(text())
    }

    // Top row: Hardware output sinks (nanoKONTROL2 upper knobs)
    readonly property var hardwareSinks: {
        const _rev = root.configRevision;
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
            if (root.isVirtualSinkName(name) || root.configuredMonitorTargets.indexOf(name) !== -1) {
                continue;
            }
            result.push(node);
        }
        result.sort(function(a, b) {
            return root.orderIndexIn(a, root.configuredHardwareOrder) - root.orderIndexIn(b, root.configuredHardwareOrder);
        });
        return result;
    }

    // Bottom row: Configured Sources (e.g. Mikrofon) + Virtual mixer sinks (nanoKONTROL2 lower faders)
    readonly property var faderNodes: {
        const _rev = root.configRevision;
        const result = [];
        const allNodes = Pipewire.nodes.values;
        for (let i = 0; i < allNodes.length; i++) {
            const node = allNodes[i];
            if (!node || node.isStream) {
                continue;
            }
            const name = node.name || "";
            if (node.isSink && node.audio && root.isVirtualSinkName(name)) {
                result.push(node);
            } else if (!node.isSink && root.isConfiguredSourceName(name)) {
                // Include even if node.audio is null (PipeWire Audio/Source/Virtual like easyeffects_source)
                result.push(node);
            }
        }
        result.sort(function(a, b) {
            return root.orderIndexIn(a, root.configuredFaderOrder) - root.orderIndexIn(b, root.configuredFaderOrder);
        });
        return result;
    }

    readonly property var fallbackSourceNodes: {
        const result = [];
        for (let i = 0; i < root.faderNodes.length; i++) {
            const node = root.faderNodes[i];
            if (node && !node.isSink && !node.audio && node.name) {
                result.push(node);
            }
        }
        return result;
    }

    readonly property bool activeSourceInFaders: {
        if (root.activeKind !== "source" || !root.activeTarget) return false;
        for (let i = 0; i < root.faderNodes.length; i++) {
            const node = root.faderNodes[i];
            if (node && !node.isSink && root.matchesSinkTarget(node.name, root.activeTarget)) {
                return true;
            }
        }
        return false;
    }

    readonly property var allTrackedSinks: {
        const combined = root.hardwareSinks.concat(root.faderNodes);
        const withAudio = [];
        for (let i = 0; i < combined.length; i++) {
            if (combined[i] && combined[i].audio) {
                withAudio.push(combined[i]);
            }
        }
        return withAudio;
    }

    // Fixed 8-channel nanoKONTROL2 slots for upper Knobs (CC 16..23)
    readonly property var knobSlots: {
        const _rev = root.configRevision;
        const hw = root.hardwareSinks;
        const slots = [];
        for (let ch = 0; ch < 8; ch++) {
            const cc = 16 + ch;
            const mapping = root.rawMappings ? (root.rawMappings[String(cc)] || null) : null;
            let matchedNode = null;
            if (mapping && mapping.type === "Sink" && mapping.target) {
                for (let i = 0; i < hw.length; i++) {
                    if (hw[i] && root.matchesSinkTarget(hw[i].name, mapping.target)) {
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
        const _rev = root.configRevision;
        const faders = root.faderNodes;
        const slots = [];
        for (let ch = 0; ch < 8; ch++) {
            const cc = ch;
            const mapping = root.rawMappings ? (root.rawMappings[String(cc)] || null) : null;
            let matchedNode = null;
            if (mapping) {
                const effTarget = mapping.target ? String(mapping.target) : (mapping.type === "MonitorVolume" ? "mk_monitor" : "");
                if (effTarget && (mapping.type === "VirtualSink" || mapping.type === "MonitorVolume")) {
                    for (let i = 0; i < faders.length; i++) {
                        if (faders[i] && faders[i].isSink && root.matchesSinkTarget(faders[i].name, effTarget)) {
                            matchedNode = faders[i];
                            break;
                        }
                    }
                } else if (effTarget && mapping.type === "Source") {
                    for (let i = 0; i < faders.length; i++) {
                        if (faders[i] && !faders[i].isSink && root.matchesSinkTarget(faders[i].name, effTarget)) {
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
            } else if (mapping && mapping.type === "VirtualSink" && root.virtualSinkMeta[mapping.target]) {
                cfgLabel = root.virtualSinkMeta[mapping.target].label || "";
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
        objects: root.allTrackedSinks
    }

    // Automatically show OSD whenever the PipeWire default sink changes
    Connections {
        target: Pipewire
        function onDefaultAudioSinkChanged() {
            const sink = Pipewire.defaultAudioSink;
            if (!sink) return;
            if (root._lastDefaultSinkId === -1) {
                root._lastDefaultSinkId = sink.id;
                return;
            }
            if (sink.id === root._lastDefaultSinkId) return;
            root._lastDefaultSinkId = sink.id;
            root.triggerOsd("defaultsink", sink.name || "", root.sinkDisplayName(sink, ""), -1);
        }
    }

    // Single shared peak monitor per sink/source:
    // - Output sinks & virtual sinks stay live while either the OSD or the desktop widget is active
    // - Input sources (microphones) are only monitored while the short OSD overlay is visible
    Variants {
        model: root.allTrackedSinks

        QtObject {
            id: monitorHolder
            required property var modelData
            readonly property int nodeId: modelData ? modelData.id : -1
            readonly property bool monitorActive: (modelData && modelData.isSink) ? root.outputPeaksActive : root.osdVisible
            property real targetPeak: 0.0
            property real smoothedPeak: 0.0

            onMonitorActiveChanged: {
                if (!monitorActive) {
                    holdTimer.stop();
                    monitorHolder.targetPeak = 0.0;
                    monitorHolder.smoothedPeak = 0.0;
                    root.setSinkPlaying(monitorHolder.nodeId, false);
                    root.setSinkPeak(monitorHolder.nodeId, 0.0);
                }
            }

            property PwNodePeakMonitor monitor: PwNodePeakMonitor {
                node: monitorHolder.modelData
                enabled: monitorHolder.monitorActive
                onPeakChanged: {
                    const p = isNaN(peak) ? 0.0 : peak;
                    const visual = Math.min(1.0, Math.sqrt(Math.max(0.0, p)) * 1.15);
                    monitorHolder.targetPeak = visual;
                    if (visual > monitorHolder.smoothedPeak) {
                        monitorHolder.smoothedPeak = monitorHolder.smoothedPeak + (visual - monitorHolder.smoothedPeak) * 0.45;
                        root.setSinkPeak(monitorHolder.nodeId, monitorHolder.smoothedPeak);
                    }
                    if (p > 0.0015) {
                        root.setSinkPlaying(monitorHolder.nodeId, true);
                        holdTimer.restart();
                    }
                }
            }

            // Smooth VU ballistics: relaxed decay at ~30fps while active
            property Timer decayTimer: Timer {
                interval: 33
                repeat: true
                running: monitorHolder.monitorActive && (monitorHolder.smoothedPeak > 0.003 || monitorHolder.targetPeak > 0.003)
                onTriggered: {
                    const cur = monitorHolder.smoothedPeak;
                    const tgt = monitorHolder.targetPeak;
                    let next = cur;
                    if (tgt > cur) {
                        next = cur + (tgt - cur) * 0.35;
                    } else {
                        // Gentle falloff (~0.7s from full scale to zero)
                        next = Math.max(tgt, cur * 0.88 - 0.004);
                    }
                    if (next < 0.003 && tgt < 0.003) {
                        next = 0.0;
                    }
                    monitorHolder.smoothedPeak = next;
                    root.setSinkPeak(monitorHolder.nodeId, next);
                }
            }

            property Timer holdTimer: Timer {
                interval: 700
                repeat: false
                onTriggered: {
                    monitorHolder.targetPeak = 0.0;
                    root.setSinkPlaying(monitorHolder.nodeId, false);
                }
            }
        }
    }

    // Poll volume/mute via pactl and stream live peak levels via parec for virtual sources
    // without PwNode.audio (e.g. easyeffects_source, media.class=Audio/Source/Virtual),
    // where Quickshell's PwNodePeakMonitor does not attach.
    Variants {
        model: root.fallbackSourceNodes

        QtObject {
            id: srcPoller
            required property var modelData
            readonly property int nodeId: modelData ? modelData.id : -1
            readonly property string sourceName: (modelData && modelData.name) ? modelData.name : ""
            property real targetPeak: 0.0
            property real smoothedPeak: 0.0

            property Process proc: Process {
                command: ["sh", "-c", "pactl get-source-volume \"$1\" && pactl get-source-mute \"$1\"", "_", srcPoller.sourceName]
                running: false
                stdout: StdioCollector {
                    onStreamFinished: {
                        const txt = text || "";
                        const volMatch = txt.match(/(\d+)%/);
                        const vol = volMatch ? (parseInt(volMatch[1], 10) / 100.0) : null;
                        const mutedMatch = /(?:Mute|Stumm):\s*(yes|ja|no|nein)/i.exec(txt);
                        const muted = mutedMatch ? /^(yes|ja)$/i.test(mutedMatch[1]) : null;
                        root.updateSourceState(srcPoller.sourceName, vol, muted);
                    }
                }
            }

            property Process peakProc: Process {
                running: root.osdVisible && srcPoller.sourceName.length > 0
                command: [
                    "python3", "-u", "-c",
                    "import ctypes, signal, struct, subprocess, sys\n" +
                    "def pdeath():\n" +
                    "    try:\n" +
                    "        ctypes.CDLL('libc.so.6').prctl(1, signal.SIGTERM)\n" +
                    "    except Exception:\n" +
                    "        pass\n" +
                    "src = sys.argv[1]\n" +
                    "p = subprocess.Popen(['parec', '--device=' + src, '--format=float32le', '--channels=1', '--rate=8000', '--latency-msec=30', '--process-time-msec=20', '--client-name=midikontrol-osd', '--stream-name=peak-meter'], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, preexec_fn=pdeath)\n" +
                    "def stop(*_):\n" +
                    "    try: p.terminate()\n" +
                    "    except Exception: pass\n" +
                    "    sys.exit(0)\n" +
                    "signal.signal(signal.SIGTERM, stop)\n" +
                    "signal.signal(signal.SIGINT, stop)\n" +
                    "chunk = 256 * 4\n" +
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
                    "    except Exception: pass\n",
                    srcPoller.sourceName
                ]
                stdout: SplitParser {
                    onRead: data => {
                        if (!root.osdVisible) return;
                        const p = parseFloat(data);
                        if (isNaN(p)) return;
                        const visual = Math.min(1.0, Math.sqrt(Math.max(0.0, p)) * 1.15);
                        srcPoller.targetPeak = visual;
                        if (visual > srcPoller.smoothedPeak) {
                            srcPoller.smoothedPeak = srcPoller.smoothedPeak + (visual - srcPoller.smoothedPeak) * 0.45;
                            root.setSinkPeak(srcPoller.nodeId, srcPoller.smoothedPeak);
                        }
                        if (p > 0.0015) {
                            root.setSinkPlaying(srcPoller.nodeId, true);
                            srcHoldTimer.restart();
                        }
                    }
                }
            }

            property Timer srcDecayTimer: Timer {
                interval: 33
                repeat: true
                running: root.osdVisible && (srcPoller.smoothedPeak > 0.003 || srcPoller.targetPeak > 0.003)
                onTriggered: {
                    const cur = srcPoller.smoothedPeak;
                    const tgt = srcPoller.targetPeak;
                    let next = cur;
                    if (tgt > cur) {
                        next = cur + (tgt - cur) * 0.35;
                    } else {
                        next = Math.max(tgt, cur * 0.88 - 0.004);
                    }
                    if (next < 0.003 && tgt < 0.003) {
                        next = 0.0;
                    }
                    srcPoller.smoothedPeak = next;
                    root.setSinkPeak(srcPoller.nodeId, next);
                }
            }

            property Timer srcHoldTimer: Timer {
                interval: 700
                repeat: false
                onTriggered: {
                    srcPoller.targetPeak = 0.0;
                    root.setSinkPlaying(srcPoller.nodeId, false);
                }
            }

            property Connections osdConn: Connections {
                target: root
                function onOsdVisibleChanged() {
                    if (root.osdVisible) {
                        if (!srcPoller.proc.running && srcPoller.sourceName.length > 0) {
                            srcPoller.proc.running = true;
                        }
                    } else {
                        srcHoldTimer.stop();
                        srcPoller.targetPeak = 0.0;
                        srcPoller.smoothedPeak = 0.0;
                        root.setSinkPlaying(srcPoller.nodeId, false);
                        root.setSinkPeak(srcPoller.nodeId, 0.0);
                    }
                }
            }

            Component.onCompleted: {
                if (sourceName.length > 0) {
                    proc.running = true;
                }
            }

            Component.onDestruction: {
                peakProc.running = false;
            }
        }
    }

    Timer {
        id: hideTimer
        interval: 3200
        repeat: false
        onTriggered: root.osdVisible = false
    }

    function triggerOsd(kind, target, label, percent, routeTargets, timeoutMs, monitorActive) {
        if (kind === "routing_cancel") {
            hideTimer.stop();
            root.osdVisible = false;
            return;
        }
        root.activeKind = kind || "sink";
        root.activeTarget = target || "";
        root.activeLabel = label || "";
        root.activeRouteTargets = Array.isArray(routeTargets) ? routeTargets : [];
        root.activePercent = (percent !== undefined && percent !== null) ? percent : -1;
        root.activeMonitor = !!monitorActive;
        root.osdVisible = true;
        hideTimer.interval = (timeoutMs && timeoutMs > 0) ? timeoutMs : 3200;
        hideTimer.restart();
    }

    // Watch trigger file updated by midikontrol-rust
    FileView {
        id: triggerWatcher
        path: root.triggerFilePath
        watchChanges: true
        printErrors: false
        onFileChanged: reload()
        onLoaded: {
            const raw = (text() || "").trim();
            if (raw.length === 0) {
                root._triggerInitialized = true;
                return;
            }
            try {
                const payload = JSON.parse(raw);
                const ts = payload.ts || 0;
                if (!root._triggerInitialized) {
                    root._triggerInitialized = true;
                    root._lastTriggerTs = ts;
                    return;
                }
                if (ts !== 0 && ts === root._lastTriggerTs) return;
                root._lastTriggerTs = ts;
                const kind = payload.kind || "sink";
                const target = payload.target || "";
                const label = payload.label || "";
                const percent = payload.percent !== undefined ? payload.percent : -1;
                const routeTargets = Array.isArray(payload.route_targets) ? payload.route_targets : [];
                const timeoutMs = payload.timeout_ms || 0;
                const monitorActive = !!payload.active;
                if (kind === "source" && target.length > 0) {
                    const volOpt = percent >= 0 ? (percent / 100.0) : null;
                    const mutedOpt = (payload.muted !== undefined && payload.muted !== null) ? !!payload.muted : null;
                    if (volOpt !== null || mutedOpt !== null) {
                        root.updateSourceState(target, volOpt, mutedOpt);
                    }
                }
                root.triggerOsd(kind, target, label, percent, routeTargets, timeoutMs, monitorActive);
            } catch (e) {
                // Ignore partial writes while file is being rewritten
            }
        }
    }

    // Detect KDE primary display name (priority 1) via kscreen-doctor so the desktop widget sticks to it
    Process {
        id: primaryScreenDetector
        command: ["kscreen-doctor", "-o"]
        running: true
        stdout: StdioCollector {
            onStreamFinished: {
                const clean = (text || "").replace(/\x1b\[[0-9;]*m/g, "");
                const lines = clean.split("\n");
                let curName = "";
                for (let i = 0; i < lines.length; i++) {
                    const line = lines[i];
                    const outMatch = /^Output:\s+\d+\s+(\S+)/.exec(line.trim());
                    if (outMatch) {
                        curName = outMatch[1];
                    } else if (curName.length > 0 && /\bpriority\s+1\b/.test(line)) {
                        root.primaryScreenName = curName;
                        return;
                    }
                }
            }
        }
    }

    // IPC for manual testing, desktop widget toggle, or hotkeys:
    //   quickshell ipc -c midikontrol-osd call osd test
    //   quickshell ipc -c midikontrol-osd call osd toggleWidget
    IpcHandler {
        target: "osd"
        function test(): void {
            root.triggerOsd("sink", "", "", -1);
        }
        function show(kind: string, target: string, label: string, percent: int): void {
            root.triggerOsd(kind, target, label, percent);
        }
        function hide(): void {
            hideTimer.stop();
            root.osdVisible = false;
        }
        function toggleWidget(): void {
            root.desktopWidgetEnabled = !root.desktopWidgetEnabled;
        }
        function showWidget(): void {
            root.desktopWidgetEnabled = true;
        }
        function hideWidget(): void {
            root.desktopWidgetEnabled = false;
        }
        function reloadTheme(): void {
            activeThemeWatcher.reload();
            if (themeJsonWatcher.path.length > 0) {
                themeJsonWatcher.reload();
            }
        }
    }

    // Reusable 8-channel nanoKONTROL2 mixer card (used for both the transient OSD overlay and the desktop widget)
    component MixerCard : Rectangle {
        id: card
        property bool isDesktopWidget: false

        width: Math.max(280, mainCol.implicitWidth + 32)
        height: mainCol.implicitHeight + 28
        radius: 16
        color: isDesktopWidget ? root.withAlpha(root.bgColor, 0.80) : root.bgColor
        border.width: 1
        border.color: root.borderColor

                    ColumnLayout {
                        id: mainCol
                        anchors.centerIn: parent
                        spacing: 10

                        // Compact header banner shown for default-sink switch, live routing, monitor mode, or command trigger
                        Rectangle {
                            visible: !card.isDesktopWidget && (root.activeKind === "defaultsink"
                                || root.activeKind === "routing_pick"
                                || root.activeKind === "routing_applied"
                                || root.activeKind === "source_monitor"
                                || (root.activeKind === "command" && root.activeLabel.length > 0))
                            Layout.fillWidth: true
                            Layout.preferredHeight: 30
                            radius: 9
                            color: root.activeKind === "source_monitor" && root.activeMonitor
                                ? root.withAlpha(root.muteColor, 0.22)
                                : root.withAlpha(root.accentColor, root.activeKind === "routing_pick" ? 0.22 : 0.14)
                            border.width: 1
                            border.color: root.activeKind === "source_monitor" && root.activeMonitor
                                ? root.withAlpha(root.muteColor, 0.75)
                                : root.withAlpha(root.accentColor, root.activeKind === "routing_pick" ? 0.75 : 0.45)

                            RowLayout {
                                anchors.fill: parent
                                anchors.leftMargin: 12
                                anchors.rightMargin: 12
                                spacing: 8

                                Text {
                                    text: {
                                        if (root.activeKind === "routing_pick") {
                                            return "🔀 Ausgang für „" + root.activeLabel + "“:";
                                        }
                                        if (root.activeKind === "routing_applied") {
                                            return "✓ " + root.activeLabel + " →";
                                        }
                                        if (root.activeKind === "source_monitor") {
                                            return root.activeMonitor ? "🎧 Monitor AN:" : "🎧 Monitor AUS:";
                                        }
                                        if (root.activeKind === "command") {
                                            return "⚡ Aktion:";
                                        }
                                        return "★ Standard-Ausgang:";
                                    }
                                    font.pixelSize: 11
                                    font.weight: Font.DemiBold
                                    color: root.activeKind === "source_monitor" && root.activeMonitor
                                        ? root.muteColor
                                        : root.accentColor
                                }

                                Text {
                                    readonly property string bannerValue: {
                                        if (root.activeKind === "routing_pick") {
                                            return root.formatRouteTargets(root.activeRouteTargets) + "  ·  Knob = An/Aus · S = Fertig";
                                        }
                                        if (root.activeKind === "routing_applied") {
                                            return root.formatRouteTargets(root.activeRouteTargets);
                                        }
                                        if (root.activeKind === "source_monitor") {
                                            const srcName = root.activeLabel.length > 0 ? root.activeLabel : "Mikrofon";
                                            if (root.activeMonitor) {
                                                return srcName + " → " + root.formatRouteTargets(root.activeRouteTargets);
                                            }
                                            return srcName;
                                        }
                                        if (root.activeKind === "command") {
                                            return root.activeLabel;
                                        }
                                        if (root.activeLabel && root.activeLabel.length > 0) return root.activeLabel;
                                        return root.sinkDisplayName(Pipewire.defaultAudioSink, "");
                                    }
                                    text: bannerValue
                                    font.pixelSize: 12
                                    font.weight: Font.Bold
                                    color: root.textColor
                                    elide: Text.ElideRight
                                    Layout.fillWidth: true
                                }
                            }
                        }

                        // ============================================================
                        // TOP ROW: All 8 nanoKONTROL2 Rotary Knobs (Ch 1..8 / CC 16..23)
                        // ============================================================
                        RowLayout {
                            id: knobsRow
                            Layout.alignment: Qt.AlignHCenter
                            spacing: 8

                            Repeater {
                                model: root.knobSlots

                                Rectangle {
                                    id: knobCol
                                    required property var modelData
                                    readonly property var slot: modelData
                                    readonly property var node: slot.node
                                    readonly property bool isAssigned: node !== null
                                    readonly property bool isOffline: !isAssigned && slot.mapping !== null && slot.mapping.type === "Sink"
                                    readonly property bool isDefault: isAssigned && Pipewire.defaultAudioSink !== null && Pipewire.defaultAudioSink.id === node.id
                                    readonly property bool isRoutingSelected: !card.isDesktopWidget && isAssigned
                                        && (root.activeKind === "routing_pick" || root.activeKind === "routing_applied")
                                        && root.nodeInTargetList(node.name, root.activeRouteTargets)
                                    readonly property bool isHighlighted: {
                                        if (card.isDesktopWidget || !isAssigned) return false;
                                        if (root.activeKind === "defaultsink") return isDefault;
                                        if (root.activeKind === "routing_pick" || root.activeKind === "routing_applied") {
                                            if (root.activeRouteTargets.length > 0) {
                                                return isRoutingSelected;
                                            }
                                            return isDefault;
                                        }
                                        if (root.activeKind === "source_monitor" && root.activeMonitor) {
                                            if (root.activeRouteTargets.length > 0) {
                                                return root.nodeInTargetList(node.name, root.activeRouteTargets);
                                            }
                                            return isDefault;
                                        }
                                        if (root.activeKind !== "sink" || !root.activeTarget) return false;
                                        return root.matchesSinkTarget(node.name, root.activeTarget);
                                    }
                                    readonly property bool isMuted: isAssigned && node.audio ? node.audio.muted : false
                                    readonly property real rawVol: isAssigned && node.audio && !isNaN(node.audio.volume) ? node.audio.volume : 0
                                    readonly property real volRatio: Math.max(0, Math.min(1.0, rawVol))
                                    readonly property int volPercent: Math.round(rawVol * 100)
                                    readonly property real livePeak: isAssigned ? (root.sinkPeaks[node.id] || 0.0) : 0.0
                                    readonly property bool isPlaying: isAssigned && !!root.sinkPlaying[node.id] && !isMuted
                                    readonly property string displayName: isAssigned
                                        ? root.sinkDisplayName(node, "Ausgang")
                                        : (isOffline && slot.configuredLabel.length > 0 ? slot.configuredLabel : ("Ch " + slot.channel))

                                    Layout.preferredWidth: 104
                                    Layout.preferredHeight: 146
                                    implicitWidth: 104
                                    implicitHeight: 146
                                    opacity: isAssigned ? 1.0 : (isOffline ? 0.55 : 0.35)
                                    radius: 12
                                    color: isMuted
                                        ? root.withAlpha(root.muteColor, 0.10)
                                        : (isHighlighted
                                            ? root.withAlpha(root.accentColor, 0.14)
                                            : (isDefault ? root.withAlpha(root.accentColor, 0.07) : Qt.rgba(1.0, 1.0, 1.0, 0.025)))
                                    border.width: 1
                                    border.color: isMuted
                                        ? root.withAlpha(root.muteColor, 0.55)
                                        : (isHighlighted
                                            ? root.withAlpha(root.accentColor, 0.65)
                                            : (isDefault ? root.withAlpha(root.accentColor, 0.35) : Qt.rgba(1.0, 1.0, 1.0, 0.05)))

                                    ColumnLayout {
                                        anchors.fill: parent
                                        anchors.margins: 8
                                        spacing: 4

                                        // Top status badges
                                        RowLayout {
                                            Layout.fillWidth: true
                                            Layout.preferredHeight: 16
                                            spacing: 4

                                            Item { Layout.fillWidth: true }

                                            Rectangle {
                                                visible: knobCol.isRoutingSelected
                                                Layout.preferredHeight: 15
                                                Layout.preferredWidth: hwRouteLabel.implicitWidth + 8
                                                radius: 7
                                                color: root.withAlpha(root.activeGreen, 0.24)
                                                border.width: 1
                                                border.color: root.withAlpha(root.activeGreen, 0.75)

                                                Text {
                                                    id: hwRouteLabel
                                                    anchors.centerIn: parent
                                                    text: "✓ AKTIV"
                                                    font.pixelSize: 8
                                                    font.weight: Font.Bold
                                                    color: root.activeGreen
                                                }
                                            }

                                            Rectangle {
                                                visible: knobCol.isDefault && !knobCol.isRoutingSelected
                                                Layout.preferredHeight: 15
                                                Layout.preferredWidth: hwStdLabel.implicitWidth + 8
                                                radius: 7
                                                color: root.withAlpha(root.accentColor, 0.22)
                                                border.width: 1
                                                border.color: root.withAlpha(root.accentColor, 0.65)

                                                Text {
                                                    id: hwStdLabel
                                                    anchors.centerIn: parent
                                                    text: "★ STD"
                                                    font.pixelSize: 8
                                                    font.weight: Font.Bold
                                                    color: root.accentColor
                                                }
                                            }

                                            Rectangle {
                                                visible: knobCol.isMuted
                                                Layout.preferredHeight: 15
                                                Layout.preferredWidth: hwMuteLabel.implicitWidth + 8
                                                radius: 7
                                                color: root.withAlpha(root.muteColor, 0.24)
                                                border.width: 1
                                                border.color: root.withAlpha(root.muteColor, 0.70)

                                                Text {
                                                    id: hwMuteLabel
                                                    anchors.centerIn: parent
                                                    text: "🔇"
                                                    font.pixelSize: 8
                                                    font.weight: Font.Bold
                                                    color: root.muteColor
                                                }
                                            }

                                            Rectangle {
                                                visible: knobCol.isPlaying
                                                Layout.preferredWidth: 7
                                                Layout.preferredHeight: 7
                                                radius: 4
                                                color: knobCol.livePeak > 0.85
                                                    ? root.activeHigh
                                                    : (knobCol.livePeak > 0.60 ? root.activeMid : root.activeGreen)
                                            }

                                            Item { Layout.fillWidth: true }
                                        }

                                        // Rotary Knob Dial (Canvas)
                                        Item {
                                            Layout.alignment: Qt.AlignHCenter
                                            Layout.preferredWidth: 72
                                            Layout.preferredHeight: 72

                                            Canvas {
                                                id: knobCanvas
                                                anchors.fill: parent

                                                property real ratio: knobCol.volRatio
                                                property bool muted: knobCol.isMuted
                                                property bool highlighted: knobCol.isHighlighted
                                                property bool isDef: knobCol.isDefault
                                                property real peak: knobCol.livePeak
                                                property color accent: root.accentColor

                                                onRatioChanged: requestPaint()
                                                onMutedChanged: requestPaint()
                                                onHighlightedChanged: requestPaint()
                                                onIsDefChanged: requestPaint()
                                                onPeakChanged: requestPaint()
                                                onAccentChanged: requestPaint()
                                                onVisibleChanged: if (visible) requestPaint()
                                                Component.onCompleted: requestPaint()

                                                onPaint: {
                                                    const ctx = getContext("2d");
                                                    ctx.reset();
                                                    const w = width;
                                                    const h = height;
                                                    const cx = w / 2;
                                                    const cy = h / 2;
                                                    const r = Math.min(w, h) / 2 - 7;

                                                    // 270-degree sweep: from 135 deg (bottom-left) to 405 deg (bottom-right)
                                                    const startAngle = Math.PI * 0.75;
                                                    const sweep = Math.PI * 1.5;
                                                    const endAngle = startAngle + sweep;
                                                    const valAngle = startAngle + sweep * ratio;

                                                    // Outer subtle VU ring when audio is playing
                                                    if (!muted && peak > 0.02) {
                                                        const vuEnd = startAngle + sweep * Math.min(1.0, peak);
                                                        ctx.beginPath();
                                                        ctx.arc(cx, cy, r + 4, startAngle, vuEnd, false);
                                                        ctx.lineWidth = 2.2;
                                                        ctx.lineCap = "round";
                                                        ctx.strokeStyle = peak > 0.85
                                                            ? root.activeHigh
                                                            : (peak > 0.60 ? root.activeMid : root.activeGreen);
                                                        ctx.stroke();
                                                    }

                                                    // Background arc track
                                                    ctx.beginPath();
                                                    ctx.arc(cx, cy, r, startAngle, endAngle, false);
                                                    ctx.lineWidth = 5.5;
                                                    ctx.lineCap = "round";
                                                    ctx.strokeStyle = "rgba(255, 255, 255, 0.10)";
                                                    ctx.stroke();

                                                    // Filled value arc
                                                    if (ratio > 0.005) {
                                                        ctx.beginPath();
                                                        ctx.arc(cx, cy, r, startAngle, valAngle, false);
                                                        ctx.lineWidth = 5.5;
                                                        ctx.lineCap = "round";
                                                        ctx.strokeStyle = muted
                                                            ? root.withAlpha(root.muteColor, 0.55)
                                                            : (highlighted ? root.accentColor : (isDef ? root.streamingColor : "rgba(220, 223, 228, 0.55)"));
                                                        ctx.stroke();
                                                    }

                                                    // Inner rotary dial cap
                                                    ctx.beginPath();
                                                    ctx.arc(cx, cy, r - 8, 0, Math.PI * 2, false);
                                                    ctx.fillStyle = "rgba(255, 255, 255, 0.05)";
                                                    ctx.fill();
                                                    ctx.lineWidth = 1;
                                                    ctx.strokeStyle = highlighted
                                                        ? root.withAlpha(root.accentColor, 0.45)
                                                        : "rgba(255, 255, 255, 0.10)";
                                                    ctx.stroke();

                                                    // Pointer tick on knob edge
                                                    const px = cx + Math.cos(valAngle) * (r - 12);
                                                    const py = cy + Math.sin(valAngle) * (r - 12);
                                                    const pxOut = cx + Math.cos(valAngle) * (r - 8);
                                                    const pyOut = cy + Math.sin(valAngle) * (r - 8);
                                                    ctx.beginPath();
                                                    ctx.moveTo(px, py);
                                                    ctx.lineTo(pxOut, pyOut);
                                                    ctx.lineWidth = 2.4;
                                                    ctx.lineCap = "round";
                                                    ctx.strokeStyle = muted
                                                        ? root.muteColor
                                                        : (highlighted ? root.peakCapColor : root.textColor);
                                                    ctx.stroke();
                                                }
                                            }

                                            // Center percentage readout inside the knob
                                            Text {
                                                anchors.centerIn: parent
                                                text: !knobCol.isAssigned
                                                    ? (knobCol.isOffline ? "OFF" : "—")
                                                    : (knobCol.isMuted ? "🔇" : (knobCol.volPercent + "%"))
                                                font.pixelSize: knobCol.isAssigned ? 11 : 10
                                                font.weight: Font.Bold
                                                font.family: "monospace"
                                                color: !knobCol.isAssigned
                                                    ? root.mutedTextColor
                                                    : (knobCol.isMuted
                                                        ? root.muteColor
                                                        : (knobCol.isHighlighted ? root.accentColor : root.textColor))
                                            }
                                        }

                                        // Hardware sink label
                                        Text {
                                            Layout.fillWidth: true
                                            text: knobCol.displayName
                                            font.pixelSize: 10
                                            font.weight: knobCol.isHighlighted || knobCol.isDefault ? Font.DemiBold : Font.Normal
                                            color: knobCol.isMuted ? root.mutedTextColor : root.textColor
                                            horizontalAlignment: Text.AlignHCenter
                                            maximumLineCount: 2
                                            wrapMode: Text.Wrap
                                            elide: Text.ElideRight
                                        }
                                    }
                                }
                            }
                        }

                        // Subtle separator between Knobs (Outputs) and Faders (Sources & Virtual Channels)
                        Rectangle {
                            Layout.fillWidth: true
                            Layout.preferredHeight: 1
                            color: Qt.rgba(1.0, 1.0, 1.0, 0.08)
                        }

                        // ============================================================
                        // BOTTOM ROW: All 8 nanoKONTROL2 Vertical Faders (Ch 1..8 / CC 0..7)
                        // ============================================================
                        RowLayout {
                            id: fadersRow
                            Layout.alignment: Qt.AlignHCenter
                            spacing: 8

                            Repeater {
                                model: root.faderSlots

                                Rectangle {
                                    id: faderCol
                                    required property var modelData
                                    readonly property var slot: modelData
                                    readonly property var node: slot.node
                                    readonly property bool isAssigned: node !== null
                                    readonly property bool isSource: isAssigned && !node.isSink
                                    readonly property bool isHighlighted: {
                                        if (card.isDesktopWidget || !isAssigned || !root.activeTarget) return false;
                                        if (isSource) {
                                            if (root.activeKind !== "source" && root.activeKind !== "source_monitor") return false;
                                        } else {
                                            if (root.activeKind !== "virtual_sink"
                                                && root.activeKind !== "routing_pick"
                                                && root.activeKind !== "routing_applied") {
                                                return false;
                                            }
                                        }
                                        return root.matchesSinkTarget(node.name, root.activeTarget);
                                    }
                                    readonly property var fallbackState: isAssigned ? (root.sourceStates[node.name || ""] || null) : null
                                    readonly property bool isMuted: isAssigned
                                        ? (node.audio ? node.audio.muted : (fallbackState ? !!fallbackState.muted : false))
                                        : false
                                    readonly property real rawVol: isAssigned
                                        ? (node.audio && !isNaN(node.audio.volume)
                                            ? node.audio.volume
                                            : (fallbackState && !isNaN(fallbackState.volume) ? fallbackState.volume : 0))
                                        : 0
                                    readonly property real volRatio: Math.max(0, Math.min(1.0, rawVol))
                                    readonly property int volPercent: Math.round(rawVol * 100)
                                    readonly property real livePeak: isAssigned ? (root.sinkPeaks[node.id] || 0.0) : 0.0
                                    readonly property bool isPlaying: isAssigned && !!root.sinkPlaying[node.id] && !isMuted
                                    readonly property string displayName: isAssigned
                                        ? root.sinkDisplayName(node, isSource ? "Mikrofon" : "Kanal")
                                        : (slot.configuredLabel.length > 0 ? slot.configuredLabel : ("Ch " + slot.channel))
                                    readonly property bool isMonitorBus: slot.mapping !== null && slot.mapping.type === "MonitorVolume"
                                    readonly property string routeTag: isAssigned
                                        ? (isSource
                                            ? "🎙️ INPUT"
                                            : (isMonitorBus
                                                ? ("🎧 → " + (root.primaryMonitorSink.length > 0 ? root.hardwareSinkLabelByName(root.primaryMonitorSink) : "STD"))
                                                : root.virtualSinkRouteTag(node.name)))
                                        : "frei"
                                    readonly property bool isSurround: isAssigned && !isSource && root.isSurroundVirtualSink(node.name)

                                    Layout.preferredWidth: 104
                                    Layout.preferredHeight: 214
                                    implicitWidth: 104
                                    implicitHeight: 214
                                    opacity: isAssigned ? 1.0 : 0.35
                                    radius: 12
                                    color: isMuted
                                        ? root.withAlpha(root.muteColor, 0.10)
                                        : (isHighlighted
                                            ? root.withAlpha(root.accentColor, 0.14)
                                            : Qt.rgba(1.0, 1.0, 1.0, 0.025))
                                    border.width: 1
                                    border.color: isMuted
                                        ? root.withAlpha(root.muteColor, 0.55)
                                        : (isHighlighted
                                            ? root.withAlpha(root.accentColor, 0.65)
                                            : Qt.rgba(1.0, 1.0, 1.0, 0.05))

                                    ColumnLayout {
                                        anchors.fill: parent
                                        anchors.margins: 9
                                        spacing: 5

                                        // Top status badges: Muted / Active
                                        RowLayout {
                                            Layout.fillWidth: true
                                            Layout.preferredHeight: 16
                                            spacing: 4

                                            Item { Layout.fillWidth: true }

                                            Rectangle {
                                                visible: faderCol.isSurround
                                                Layout.preferredHeight: 15
                                                Layout.preferredWidth: fSurroundLabel.implicitWidth + 8
                                                radius: 7
                                                color: root.withAlpha(root.accentColor, 0.20)
                                                border.width: 1
                                                border.color: root.withAlpha(root.accentColor, 0.65)

                                                Text {
                                                    id: fSurroundLabel
                                                    anchors.centerIn: parent
                                                    text: "5.1"
                                                    font.pixelSize: 8
                                                    font.weight: Font.Bold
                                                    color: root.accentColor
                                                }
                                            }

                                            Rectangle {
                                                visible: faderCol.isMuted
                                                Layout.preferredHeight: 15
                                                Layout.preferredWidth: fMuteLabel.implicitWidth + 8
                                                radius: 7
                                                color: root.withAlpha(root.muteColor, 0.24)
                                                border.width: 1
                                                border.color: root.withAlpha(root.muteColor, 0.70)

                                                Text {
                                                    id: fMuteLabel
                                                    anchors.centerIn: parent
                                                    text: "🔇 STUMM"
                                                    font.pixelSize: 8
                                                    font.weight: Font.Bold
                                                    color: root.muteColor
                                                }
                                            }

                                            Rectangle {
                                                visible: faderCol.isPlaying
                                                Layout.preferredHeight: 15
                                                Layout.preferredWidth: fPlayRow.implicitWidth + 8
                                                radius: 7
                                                color: root.withAlpha(root.activeGreen, 0.20)
                                                border.width: 1
                                                border.color: root.withAlpha(root.activeGreen, 0.65)

                                                RowLayout {
                                                    id: fPlayRow
                                                    anchors.centerIn: parent
                                                    spacing: 3

                                                    Rectangle {
                                                        Layout.preferredWidth: 5
                                                        Layout.preferredHeight: 5
                                                        radius: 3
                                                        color: root.activeGreen
                                                    }

                                                    Text {
                                                        text: "AKTIV"
                                                        font.pixelSize: 8
                                                        font.weight: Font.Bold
                                                        color: root.activeGreen
                                                    }
                                                }
                                            }

                                            Item { Layout.fillWidth: true }
                                        }

                                        // Percentage readout
                                        Text {
                                            Layout.alignment: Qt.AlignHCenter
                                            text: !faderCol.isAssigned
                                                ? "—"
                                                : ((faderCol.isMuted ? "🔇 " : "") + faderCol.volPercent + "%")
                                            font.pixelSize: 12
                                            font.weight: Font.DemiBold
                                            font.family: "monospace"
                                            color: !faderCol.isAssigned
                                                ? root.mutedTextColor
                                                : (faderCol.isMuted
                                                    ? root.muteColor
                                                    : (faderCol.isHighlighted ? root.accentColor : root.textColor))
                                        }

                                        // Vertical Fader + Tactile Cap + Live VU Meter
                                        RowLayout {
                                            Layout.alignment: Qt.AlignHCenter
                                            Layout.fillHeight: true
                                            spacing: 8

                                            Item {
                                                id: faderArea
                                                Layout.fillHeight: true
                                                Layout.preferredWidth: 24

                                                // Fader slot track
                                                Rectangle {
                                                    id: faderTrack
                                                    anchors.horizontalCenter: parent.horizontalCenter
                                                    anchors.top: parent.top
                                                    anchors.bottom: parent.bottom
                                                    anchors.topMargin: 5
                                                    anchors.bottomMargin: 5
                                                    width: 8
                                                    radius: 4
                                                    color: Qt.rgba(1.0, 1.0, 1.0, 0.09)
                                                    clip: true

                                                    Rectangle {
                                                        anchors.left: parent.left
                                                        anchors.right: parent.right
                                                        anchors.bottom: parent.bottom
                                                        radius: 4
                                                        height: faderCol.volRatio * parent.height
                                                        color: faderCol.isMuted
                                                            ? root.withAlpha(root.muteColor, 0.50)
                                                            : (faderCol.isHighlighted ? root.accentColor : root.streamingColor)

                                                        Behavior on height {
                                                            NumberAnimation {
                                                                duration: 60
                                                                easing.type: Easing.OutQuad
                                                            }
                                                        }
                                                    }
                                                }

                                                // Tactile nanoKONTROL2 Fader Cap
                                                Rectangle {
                                                    id: faderCap
                                                    visible: faderCol.isAssigned
                                                    width: 22
                                                    height: 10
                                                    radius: 3
                                                    anchors.horizontalCenter: parent.horizontalCenter
                                                    y: (1.0 - faderCol.volRatio) * (parent.height - height)
                                                    color: faderCol.isMuted
                                                        ? root.muteColor
                                                        : (faderCol.isHighlighted ? root.peakCapColor : "#d8dce3")
                                                    border.width: 1
                                                    border.color: Qt.rgba(0, 0, 0, 0.45)

                                                    Behavior on y {
                                                        NumberAnimation {
                                                            duration: 60
                                                            easing.type: Easing.OutQuad
                                                        }
                                                    }

                                                    // Center groove line on fader cap
                                                    Rectangle {
                                                        anchors.verticalCenter: parent.verticalCenter
                                                        anchors.left: parent.left
                                                        anchors.right: parent.right
                                                        anchors.leftMargin: 4
                                                        anchors.rightMargin: 4
                                                        height: 2
                                                        radius: 1
                                                        color: faderCol.isHighlighted ? root.accentColor : Qt.rgba(0, 0, 0, 0.40)
                                                    }
                                                }
                                            }

                                            // Live audio activity VU meter
                                            Rectangle {
                                                id: vuTrack
                                                Layout.fillHeight: true
                                                Layout.preferredWidth: 5
                                                Layout.topMargin: 5
                                                Layout.bottomMargin: 5
                                                radius: 3
                                                color: Qt.rgba(1.0, 1.0, 1.0, 0.06)
                                                clip: true

                                                Rectangle {
                                                    anchors.left: parent.left
                                                    anchors.right: parent.right
                                                    anchors.bottom: parent.bottom
                                                    radius: 3
                                                    height: faderCol.isMuted ? 0 : Math.max(0, Math.min(1.0, faderCol.livePeak)) * parent.height
                                                    color: faderCol.livePeak > 0.85
                                                        ? root.activeHigh
                                                        : (faderCol.livePeak > 0.60 ? root.activeMid : root.activeGreen)

                                                    Behavior on height {
                                                        NumberAnimation {
                                                            duration: 85
                                                            easing.type: Easing.OutCubic
                                                        }
                                                    }
                                                }
                                            }
                                        }

                                        // Bottom: Virtual channel name + routing badge
                                        ColumnLayout {
                                            Layout.fillWidth: true
                                            spacing: 2

                                            Text {
                                                Layout.fillWidth: true
                                                text: faderCol.displayName
                                                font.pixelSize: 11
                                                font.weight: faderCol.isHighlighted ? Font.Bold : Font.DemiBold
                                                color: faderCol.isMuted ? root.mutedTextColor : root.textColor
                                                horizontalAlignment: Text.AlignHCenter
                                                maximumLineCount: 1
                                                elide: Text.ElideRight
                                            }

                                            Text {
                                                Layout.fillWidth: true
                                                text: faderCol.routeTag
                                                font.pixelSize: 9
                                                font.family: "monospace"
                                                color: root.mutedTextColor
                                                horizontalAlignment: Text.AlignHCenter
                                                elide: Text.ElideRight
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        // Fallback horizontal strip only if an unmapped source volume was triggered
                        Rectangle {
                            visible: !card.isDesktopWidget && root.activeKind === "source" && !root.activeSourceInFaders && root.activeLabel.length > 0 && root.activePercent >= 0
                            Layout.fillWidth: true
                            Layout.preferredHeight: 34
                            radius: 10
                            color: Qt.rgba(1.0, 1.0, 1.0, 0.04)
                            border.width: 1
                            border.color: root.withAlpha(root.accentColor, 0.30)

                            RowLayout {
                                anchors.fill: parent
                                anchors.leftMargin: 12
                                anchors.rightMargin: 12
                                spacing: 10

                                Text {
                                    text: "🎙️"
                                    font.pixelSize: 13
                                }

                                Text {
                                    text: root.activeLabel
                                    font.pixelSize: 12
                                    font.weight: Font.DemiBold
                                    color: root.textColor
                                    elide: Text.ElideRight
                                    Layout.maximumWidth: 120
                                }

                                Rectangle {
                                    Layout.fillWidth: true
                                    Layout.preferredHeight: 6
                                    radius: 3
                                    color: Qt.rgba(1.0, 1.0, 1.0, 0.09)
                                    clip: true

                                    Rectangle {
                                        height: parent.height
                                        radius: 3
                                        width: Math.max(0, Math.min(100, root.activePercent)) / 100.0 * parent.width
                                        color: root.accentColor

                                        Behavior on width {
                                            NumberAnimation {
                                                duration: 60
                                                easing.type: Easing.OutQuad
                                            }
                                        }
                                    }
                                }

                                Text {
                                    text: root.activePercent + "%"
                                    font.pixelSize: 12
                                    font.weight: Font.DemiBold
                                    font.family: "monospace"
                                    color: root.accentColor
                                }
                            }
                        }
                    }
    }

    // Persistent click-through desktop widget on the wallpaper of the primary monitor (bottom-left)
    Variants {
        model: (root.desktopWidgetEnabled && root.primaryScreen) ? [root.primaryScreen] : []

        PanelWindow {
            id: desktopWidgetWindow
            required property var modelData
            screen: modelData

            visible: root.desktopWidgetEnabled

            anchors {
                bottom: true
                left: true
            }

            WlrLayershell.layer: WlrLayer.Bottom
            WlrLayershell.keyboardFocus: WlrKeyboardFocus.None
            WlrLayershell.namespace: "midikontrol-desktop-widget"
            exclusionMode: ExclusionMode.Ignore
            color: "transparent"

            // Completely click-through across the desktop wallpaper
            mask: Region {}

            implicitWidth: widgetCard.width + 24
            implicitHeight: widgetCard.height + 64

            MixerCard {
                id: widgetCard
                isDesktopWidget: true
                x: 24
                y: 0
            }
        }
    }

    // Transient OSD overlay in the lower area of EVERY connected screen (above all windows)
    Variants {
        model: Quickshell.screens

        PanelWindow {
            id: panel
            required property var modelData
            screen: modelData

            visible: root.osdVisible || stage.opacity > 0.005

            anchors {
                top: true
                bottom: true
                left: true
                right: true
            }

            WlrLayershell.layer: WlrLayer.Overlay
            WlrLayershell.keyboardFocus: WlrKeyboardFocus.None
            WlrLayershell.namespace: "midikontrol-osd"
            exclusionMode: ExclusionMode.Ignore
            color: "transparent"

            // Click-through across the whole transparent overlay
            mask: Region {}

            Item {
                id: stage
                anchors.fill: parent
                opacity: root.osdVisible ? 1.0 : 0.0

                Behavior on opacity {
                    NumberAnimation {
                        duration: root.osdVisible ? 110 : 380
                        easing.type: Easing.OutCubic
                    }
                }

                MixerCard {
                    id: card
                    isDesktopWidget: false

                    // Horizontally centered, positioned neatly in the lower third
                    x: Math.round((parent.width - width) / 2)
                    y: Math.min(
                        parent.height - height - 28,
                        Math.round(parent.height * 0.72 - height / 2)
                    ) + (root.osdVisible ? 0 : 10)

                    Behavior on y {
                        NumberAnimation {
                            duration: root.osdVisible ? 130 : 380
                            easing.type: Easing.OutCubic
                        }
                    }

                    scale: root.osdVisible ? 1.0 : 0.96
                    Behavior on scale {
                        NumberAnimation {
                            duration: root.osdVisible ? 130 : 380
                            easing.type: Easing.OutCubic
                        }
                    }
                }
            }
        }
    }
}
