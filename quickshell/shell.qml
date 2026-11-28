import QtQuick
import QtQuick.Layouts
import Quickshell
import Quickshell.Io
import Quickshell.Services.Pipewire
import Quickshell.Wayland

ShellRoot {
    id: root

    // Voxtype-matched palette (mirrors /usr/share/voxtype/quickshell/voxtype-shared/Theme.qml)
    readonly property color bgColor: Qt.rgba(0.10, 0.10, 0.12, 0.90)
    readonly property color borderColor: Qt.rgba(1.0, 1.0, 1.0, 0.08)
    readonly property color accentColor: Qt.rgba(0.40, 0.78, 1.00, 1.0)
    readonly property color streamingColor: "#61afef"
    readonly property color muteColor: "#e06c75"
    readonly property color activeGreen: Qt.rgba(0.30, 0.85, 0.45, 1.0)
    readonly property color activeMid: Qt.rgba(0.95, 0.80, 0.30, 1.0)
    readonly property color activeHigh: Qt.rgba(0.95, 0.35, 0.30, 1.0)
    readonly property color textColor: "#dcdfe4"
    readonly property color mutedTextColor: "#abb2bf"
    readonly property color peakCapColor: "#FCFBF8"

    // Whether the OSD is currently requested to be visible (drives fade in/out)
    property bool osdVisible: false
    property string activeKind: "sink"
    property string activeTarget: ""
    property string activeLabel: ""
    property int activePercent: -1
    property bool _triggerInitialized: false
    property double _lastTriggerTs: 0

    // Live audio peak levels and playing flags per sink node.id (populated only while OSD is visible)
    property var sinkPeaks: ({})
    property var sinkPlaying: ({})

    // Ordered list of sink target strings from ~/.config/midicontrol/config.json (upper knobs, sorted by MIDI CC ID)
    property var configuredSinkOrder: []

    readonly property string triggerFilePath: {
        const xdg = Quickshell.env("XDG_RUNTIME_DIR");
        const base = (xdg && xdg.length > 0) ? xdg : "/tmp";
        return base + "/midikontrol-osd/trigger.json";
    }

    readonly property string midiConfigPath: {
        const home = Quickshell.env("HOME");
        return (home && home.length > 0 ? home : "/home/dennis") + "/.config/midicontrol/config.json";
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

    function parseMidiConfig(raw) {
        if (!raw || raw.trim().length === 0) return;
        try {
            const cfg = JSON.parse(raw);
            if (!cfg || !cfg.mappings) return;
            const entries = [];
            const keys = Object.keys(cfg.mappings);
            for (let i = 0; i < keys.length; i++) {
                const cc = parseInt(keys[i], 10);
                const mapping = cfg.mappings[keys[i]];
                if (mapping && mapping.type === "Sink" && mapping.target) {
                    entries.push({ cc: isNaN(cc) ? 9999 : cc, target: String(mapping.target) });
                }
            }
            entries.sort(function(a, b) {
                return a.cc - b.cc;
            });
            const ordered = [];
            for (let j = 0; j < entries.length; j++) {
                ordered.push(entries[j].target);
            }
            root.configuredSinkOrder = ordered;
        } catch (e) {
            console.warn("midikontrol-osd: failed to parse config.json:", e);
        }
    }

    function sinkOrderIndex(node) {
        const nodeName = (node && node.name) ? node.name : "";
        const order = root.configuredSinkOrder;
        for (let i = 0; i < order.length; i++) {
            const target = order[i];
            if (nodeName === target || nodeName.indexOf(target) === 0 || target.indexOf(nodeName) === 0) {
                return i;
            }
        }
        return 1000 + (node && node.id ? node.id : 0);
    }

    // Read midicontrol config.json to keep sink order synced with upper knobs (CC 16, 17, 18, 19, 20, ...)
    FileView {
        id: configWatcher
        path: root.midiConfigPath
        watchChanges: true
        printErrors: false
        onFileChanged: reload()
        onLoaded: root.parseMidiConfig(text())
    }

    // Filtered & knob-ordered list of real audio output sinks
    readonly property var audioSinks: {
        const _orderDep = root.configuredSinkOrder.length;
        const result = [];
        const allNodes = Pipewire.nodes.values;
        for (let i = 0; i < allNodes.length; i++) {
            const node = allNodes[i];
            if (!node || !node.isSink || node.isStream || !node.audio) {
                continue;
            }
            const nameLower = (node.name || "").toLowerCase();
            if (nameLower.indexOf("easyeffects") !== -1 || nameLower === "stereo_to_5.1") {
                continue;
            }
            result.push(node);
        }
        result.sort(function(a, b) {
            return root.sinkOrderIndex(a) - root.sinkOrderIndex(b);
        });
        return result;
    }

    // Keep PipeWire node audio properties (volume, muted) actively tracked
    PwObjectTracker {
        objects: root.audioSinks
    }

    // Single shared peak monitor per sink (active only while OSD is shown)
    Variants {
        model: root.audioSinks

        QtObject {
            id: monitorHolder
            required property var modelData
            readonly property int nodeId: modelData ? modelData.id : -1

            property PwNodePeakMonitor monitor: PwNodePeakMonitor {
                node: monitorHolder.modelData
                enabled: root.osdVisible
                onPeakChanged: {
                    const p = isNaN(peak) ? 0.0 : peak;
                    // Boost low-level signal slightly so quiet music still shows clearly
                    const visual = Math.min(1.0, Math.sqrt(Math.max(0.0, p)) * 1.15);
                    root.setSinkPeak(monitorHolder.nodeId, visual);
                    if (p > 0.0015) {
                        root.setSinkPlaying(monitorHolder.nodeId, true);
                        holdTimer.restart();
                    }
                }
            }

            property Timer holdTimer: Timer {
                interval: 450
                repeat: false
                onTriggered: {
                    root.setSinkPlaying(monitorHolder.nodeId, false);
                    root.setSinkPeak(monitorHolder.nodeId, 0.0);
                }
            }

            property Connections osdConn: Connections {
                target: root
                function onOsdVisibleChanged() {
                    if (!root.osdVisible) {
                        holdTimer.stop();
                        root.setSinkPlaying(monitorHolder.nodeId, false);
                        root.setSinkPeak(monitorHolder.nodeId, 0.0);
                    }
                }
            }
        }
    }

    Timer {
        id: hideTimer
        interval: 2000
        repeat: false
        onTriggered: root.osdVisible = false
    }

    function triggerOsd(kind, target, label, percent) {
        root.activeKind = kind || "sink";
        root.activeTarget = target || "";
        root.activeLabel = label || "";
        root.activePercent = (percent !== undefined && percent !== null) ? percent : -1;
        root.osdVisible = true;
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
                root.triggerOsd(
                    payload.kind || "sink",
                    payload.target || "",
                    payload.label || "",
                    payload.percent !== undefined ? payload.percent : -1
                );
            } catch (e) {
                // Ignore partial writes while file is being rewritten
            }
        }
    }

    // IPC for manual testing or hotkeys:
    //   quickshell ipc -c midikontrol-osd call osd test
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
    }

    // Render in the lower third of EVERY connected screen (fullscreen transparent surface like Voxtype)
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

                Rectangle {
                    id: card

                    width: Math.max(240, mainCol.implicitWidth + 28)
                    height: mainCol.implicitHeight + 28

                    // Horizontally centered, positioned in the lower third (~76% down, matching Voxtype)
                    x: Math.round((parent.width - width) / 2)
                    y: Math.round(parent.height * 0.76 - height / 2) + (root.osdVisible ? 0 : 10)

                    Behavior on y {
                        NumberAnimation {
                            duration: root.osdVisible ? 130 : 380
                            easing.type: Easing.OutCubic
                        }
                    }

                    radius: 14
                    color: root.bgColor
                    border.width: 1
                    border.color: root.borderColor

                    scale: root.osdVisible ? 1.0 : 0.96
                    Behavior on scale {
                        NumberAnimation {
                            duration: root.osdVisible ? 130 : 380
                            easing.type: Easing.OutCubic
                        }
                    }

                    ColumnLayout {
                        id: mainCol
                        anchors.centerIn: parent
                        spacing: 12

                        // Vertical sink columns side by side (ordered by midicontrol upper knobs)
                        RowLayout {
                            id: sinksRow
                            Layout.alignment: Qt.AlignHCenter
                            spacing: 10

                            Repeater {
                                model: root.audioSinks

                                Rectangle {
                                    id: sinkCol
                                    required property var modelData
                                    readonly property var node: modelData
                                    readonly property bool isDefault: Pipewire.defaultAudioSink !== null && Pipewire.defaultAudioSink.id === node.id
                                    readonly property bool isHighlighted: {
                                        if (root.activeKind === "defaultsink") return isDefault;
                                        if (root.activeKind !== "sink" || !root.activeTarget) return false;
                                        return node.name === root.activeTarget
                                            || node.name.indexOf(root.activeTarget) === 0
                                            || root.activeTarget.indexOf(node.name) === 0;
                                    }
                                    readonly property bool isMuted: node.audio ? node.audio.muted : false
                                    readonly property real volRatio: node.audio && !isNaN(node.audio.volume) ? node.audio.volume : 0
                                    readonly property int volPercent: Math.round(volRatio * 100)
                                    readonly property real livePeak: root.sinkPeaks[node.id] || 0.0
                                    readonly property bool isPlaying: !!root.sinkPlaying[node.id] && !isMuted
                                    readonly property string displayName: {
                                        if (node.description && node.description.length > 0) return node.description;
                                        if (node.nickname && node.nickname.length > 0) return node.nickname;
                                        return node.name || "Sink";
                                    }

                                    Layout.preferredWidth: 106
                                    Layout.preferredHeight: 222
                                    implicitWidth: 106
                                    implicitHeight: 222
                                    radius: 12
                                    color: isMuted
                                        ? Qt.rgba(0.88, 0.42, 0.46, 0.10)
                                        : (isHighlighted
                                            ? Qt.rgba(0.40, 0.78, 1.00, 0.14)
                                            : (isDefault ? Qt.rgba(0.40, 0.78, 1.00, 0.07) : Qt.rgba(1.0, 1.0, 1.0, 0.025)))
                                    border.width: 1
                                    border.color: isMuted
                                        ? Qt.rgba(0.88, 0.42, 0.46, 0.55)
                                        : (isHighlighted
                                            ? Qt.rgba(0.40, 0.78, 1.00, 0.65)
                                            : (isDefault ? Qt.rgba(0.40, 0.78, 1.00, 0.35) : Qt.rgba(1.0, 1.0, 1.0, 0.05)))

                                    ColumnLayout {
                                        anchors.fill: parent
                                        anchors.margins: 9
                                        spacing: 6

                                        // Top status badges: Default ("★ STD"), Playing ("●"), Mute ("🔇")
                                        RowLayout {
                                            Layout.fillWidth: true
                                            Layout.preferredHeight: 18
                                            spacing: 4

                                            Item { Layout.fillWidth: true }

                                            // Default sink badge
                                            Rectangle {
                                                visible: sinkCol.isDefault
                                                Layout.preferredHeight: 16
                                                Layout.preferredWidth: stdLabel.implicitWidth + 10
                                                radius: 8
                                                color: Qt.rgba(0.40, 0.78, 1.00, 0.22)
                                                border.width: 1
                                                border.color: Qt.rgba(0.40, 0.78, 1.00, 0.65)

                                                Text {
                                                    id: stdLabel
                                                    anchors.centerIn: parent
                                                    text: "★ STD"
                                                    font.pixelSize: 9
                                                    font.weight: Font.Bold
                                                    color: root.accentColor
                                                }
                                            }

                                            // Muted badge
                                            Rectangle {
                                                visible: sinkCol.isMuted
                                                Layout.preferredHeight: 16
                                                Layout.preferredWidth: muteLabel.implicitWidth + 10
                                                radius: 8
                                                color: Qt.rgba(0.88, 0.42, 0.46, 0.24)
                                                border.width: 1
                                                border.color: Qt.rgba(0.88, 0.42, 0.46, 0.70)

                                                Text {
                                                    id: muteLabel
                                                    anchors.centerIn: parent
                                                    text: "🔇 STUMM"
                                                    font.pixelSize: 9
                                                    font.weight: Font.Bold
                                                    color: root.muteColor
                                                }
                                            }

                                            // Active audio playback indicator badge
                                            Rectangle {
                                                visible: sinkCol.isPlaying
                                                Layout.preferredHeight: 16
                                                Layout.preferredWidth: playRow.implicitWidth + 8
                                                radius: 8
                                                color: Qt.rgba(0.30, 0.85, 0.45, 0.20)
                                                border.width: 1
                                                border.color: Qt.rgba(0.30, 0.85, 0.45, 0.65)

                                                RowLayout {
                                                    id: playRow
                                                    anchors.centerIn: parent
                                                    spacing: 3

                                                    Rectangle {
                                                        Layout.preferredWidth: 5
                                                        Layout.preferredHeight: 5
                                                        radius: 3
                                                        color: root.activeGreen
                                                    }

                                                    Text {
                                                        visible: !sinkCol.isDefault
                                                        text: "AKTIV"
                                                        font.pixelSize: 9
                                                        font.weight: Font.Bold
                                                        color: root.activeGreen
                                                    }
                                                }
                                            }

                                            Item { Layout.fillWidth: true }
                                        }

                                        // Percentage readout (still shown when muted so you know the level)
                                        Text {
                                            Layout.alignment: Qt.AlignHCenter
                                            text: (sinkCol.isMuted ? "🔇 " : "") + sinkCol.volPercent + "%"
                                            font.pixelSize: 12
                                            font.weight: Font.DemiBold
                                            font.family: "monospace"
                                            color: sinkCol.isMuted
                                                ? root.muteColor
                                                : (sinkCol.isHighlighted ? root.accentColor : root.textColor)
                                        }

                                        // Middle: vertical volume bar + live audio VU meter side by side
                                        RowLayout {
                                            Layout.alignment: Qt.AlignHCenter
                                            Layout.fillHeight: true
                                            spacing: 5

                                            // Volume bar (fills bottom-to-top)
                                            Rectangle {
                                                id: barTrack
                                                Layout.fillHeight: true
                                                Layout.preferredWidth: 14
                                                radius: 7
                                                color: Qt.rgba(1.0, 1.0, 1.0, 0.08)
                                                clip: true

                                                Rectangle {
                                                    id: barFill
                                                    anchors.left: parent.left
                                                    anchors.right: parent.right
                                                    anchors.bottom: parent.bottom
                                                    radius: 7
                                                    height: Math.max(0, Math.min(1.0, sinkCol.volRatio)) * parent.height
                                                    color: sinkCol.isMuted
                                                        ? Qt.rgba(0.88, 0.42, 0.46, 0.48)
                                                        : (sinkCol.isHighlighted
                                                            ? root.accentColor
                                                            : (sinkCol.isDefault ? root.streamingColor : Qt.rgba(0.86, 0.87, 0.89, 0.48)))

                                                    Behavior on height {
                                                        NumberAnimation {
                                                            duration: 60
                                                            easing.type: Easing.OutQuad
                                                        }
                                                    }

                                                    // Crisp Voxtype-style peak cap tick
                                                    Rectangle {
                                                        visible: barFill.height >= 4 && !sinkCol.isMuted
                                                        anchors.left: parent.left
                                                        anchors.right: parent.right
                                                        anchors.top: parent.top
                                                        height: 2
                                                        radius: 1
                                                        color: sinkCol.isHighlighted ? root.peakCapColor : Qt.rgba(1.0, 1.0, 1.0, 0.55)
                                                    }
                                                }
                                            }

                                            // Live audio activity VU meter (shows real-time playback on this sink)
                                            Rectangle {
                                                id: vuTrack
                                                Layout.fillHeight: true
                                                Layout.preferredWidth: 5
                                                radius: 3
                                                color: Qt.rgba(1.0, 1.0, 1.0, 0.06)
                                                clip: true

                                                Rectangle {
                                                    anchors.left: parent.left
                                                    anchors.right: parent.right
                                                    anchors.bottom: parent.bottom
                                                    radius: 3
                                                    height: sinkCol.isMuted ? 0 : Math.max(0, Math.min(1.0, sinkCol.livePeak)) * parent.height
                                                    color: sinkCol.livePeak > 0.85
                                                        ? root.activeHigh
                                                        : (sinkCol.livePeak > 0.60 ? root.activeMid : root.activeGreen)

                                                    Behavior on height {
                                                        NumberAnimation {
                                                            duration: 45
                                                            easing.type: Easing.OutQuad
                                                        }
                                                    }
                                                }
                                            }
                                        }

                                        // Bottom: sink name + bottom status bar
                                        ColumnLayout {
                                            Layout.fillWidth: true
                                            spacing: 4

                                            Text {
                                                Layout.fillWidth: true
                                                text: sinkCol.displayName
                                                font.pixelSize: 11
                                                font.weight: sinkCol.isHighlighted || sinkCol.isDefault ? Font.DemiBold : Font.Normal
                                                color: sinkCol.isMuted ? root.mutedTextColor : root.textColor
                                                horizontalAlignment: Text.AlignHCenter
                                                maximumLineCount: 2
                                                wrapMode: Text.Wrap
                                                elide: Text.ElideRight
                                            }

                                            Rectangle {
                                                Layout.alignment: Qt.AlignHCenter
                                                Layout.preferredWidth: sinkCol.isDefault ? 34 : (sinkCol.isPlaying ? 18 : 6)
                                                Layout.preferredHeight: 3
                                                radius: 2
                                                color: sinkCol.isMuted
                                                    ? root.muteColor
                                                    : (sinkCol.isDefault
                                                        ? root.accentColor
                                                        : (sinkCol.isPlaying ? root.activeGreen : Qt.rgba(1.0, 1.0, 1.0, 0.12)))
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        // Compact horizontal strip below if a microphone (source) or app volume was changed
                        Rectangle {
                            visible: (root.activeKind === "source" || root.activeKind === "app") && root.activeLabel.length > 0 && root.activePercent >= 0
                            Layout.fillWidth: true
                            Layout.preferredHeight: 34
                            radius: 10
                            color: Qt.rgba(1.0, 1.0, 1.0, 0.04)
                            border.width: 1
                            border.color: Qt.rgba(0.40, 0.78, 1.00, 0.30)

                            RowLayout {
                                anchors.fill: parent
                                anchors.leftMargin: 12
                                anchors.rightMargin: 12
                                spacing: 10

                                Text {
                                    text: root.activeKind === "source" ? "🎙️" : "🎵"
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
            }
        }
    }
}
