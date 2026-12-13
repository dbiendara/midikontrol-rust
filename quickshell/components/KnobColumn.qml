import QtQuick
import QtQuick.Layouts
import Quickshell.Services.Pipewire

// Single nanoKONTROL2 Rotary Knob channel column (Ch 1..8 / CC 16..23)
Rectangle {
    id: knobCol

    required property var slot
    required property var theme
    required property var audio
    required property var peaks
    required property bool isDesktopWidget
    required property string activeKind
    required property string activeTarget
    required property var activeRouteTargets
    required property bool activeMonitor

    readonly property var node: slot.node
    readonly property bool isAssigned: node !== null
    readonly property bool isOffline: !isAssigned && slot.mapping !== null && slot.mapping.type === "Sink"
    readonly property bool isUpmixDefault: isAssigned
        && Pipewire.defaultAudioSink !== null
        && (Pipewire.defaultAudioSink.name || "").toLowerCase() === "stereo_to_5.1"
        && (node.name || "").indexOf("iec958-ac3-surround-51") !== -1
    readonly property bool isDefault: isAssigned && Pipewire.defaultAudioSink !== null
        && (Pipewire.defaultAudioSink.id === node.id || isUpmixDefault)
    readonly property bool isRoutingSelected: !knobCol.isDesktopWidget && isAssigned
        && (knobCol.activeKind === "routing_pick" || knobCol.activeKind === "routing_applied")
        && knobCol.audio.nodeInTargetList(node.name, knobCol.activeRouteTargets)
    readonly property bool isHighlighted: {
        if (knobCol.isDesktopWidget || !isAssigned) return false;
        if (knobCol.activeKind === "defaultsink") return isDefault;
        if (knobCol.activeKind === "upmix_toggle") {
            return (node.name || "").indexOf("iec958-ac3-surround-51") !== -1;
        }
        if (knobCol.activeKind === "routing_pick" || knobCol.activeKind === "routing_applied") {
            if (knobCol.activeRouteTargets.length > 0) {
                return isRoutingSelected;
            }
            return isDefault;
        }
        if (knobCol.activeKind === "source_monitor" && knobCol.activeMonitor) {
            if (knobCol.activeRouteTargets.length > 0) {
                return knobCol.audio.nodeInTargetList(node.name, knobCol.activeRouteTargets);
            }
            return isDefault;
        }
        if (knobCol.activeKind !== "sink" || !knobCol.activeTarget) return false;
        return knobCol.audio.matchesSinkTarget(node.name, knobCol.activeTarget);
    }
    readonly property bool isMuted: isAssigned && node.audio ? node.audio.muted : false
    readonly property real rawVol: isAssigned && node.audio && !isNaN(node.audio.volume) ? node.audio.volume : 0
    readonly property real volRatio: Math.max(0, Math.min(1.0, rawVol))
    readonly property int volPercent: Math.round(rawVol * 100)
    readonly property real livePeak: isAssigned ? (knobCol.peaks.sinkPeaks[node.id] || 0.0) : 0.0
    readonly property real livePeakHold: isAssigned ? (knobCol.peaks.sinkPeakHolds[node.id] || 0.0) : 0.0
    readonly property bool isPlaying: isAssigned && !!knobCol.peaks.sinkPlaying[node.id] && !isMuted
    readonly property string displayName: isAssigned
        ? knobCol.audio.sinkDisplayName(node, "Ausgang")
        : (isOffline && slot.configuredLabel.length > 0 ? slot.configuredLabel : ("Ch " + slot.channel))

    Layout.preferredWidth: 104
    Layout.preferredHeight: 146
    implicitWidth: 104
    implicitHeight: 146
    opacity: isAssigned ? 1.0 : (isOffline ? 0.55 : 0.35)
    radius: 12
    color: isMuted
        ? knobCol.theme.withAlpha(knobCol.theme.muteColor, 0.10)
        : (isHighlighted
            ? knobCol.theme.withAlpha(knobCol.theme.accentColor, 0.14)
            : (isDefault ? knobCol.theme.withAlpha(knobCol.theme.accentColor, 0.07) : Qt.rgba(1.0, 1.0, 1.0, 0.025)))
    border.width: 1
    border.color: isMuted
        ? knobCol.theme.withAlpha(knobCol.theme.muteColor, 0.55)
        : (isHighlighted
            ? knobCol.theme.withAlpha(knobCol.theme.accentColor, 0.65)
            : (isDefault ? knobCol.theme.withAlpha(knobCol.theme.accentColor, 0.35) : Qt.rgba(1.0, 1.0, 1.0, 0.05)))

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
                color: knobCol.theme.withAlpha(knobCol.theme.activeGreen, 0.24)
                border.width: 1
                border.color: knobCol.theme.withAlpha(knobCol.theme.activeGreen, 0.75)

                Text {
                    id: hwRouteLabel
                    anchors.centerIn: parent
                    text: "✓ AKTIV"
                    font.pixelSize: 8
                    font.weight: Font.Bold
                    color: knobCol.theme.activeGreen
                }
            }

            Rectangle {
                visible: knobCol.isDefault && !knobCol.isRoutingSelected
                Layout.preferredHeight: 15
                Layout.preferredWidth: hwStdLabel.implicitWidth + 8
                radius: 7
                color: knobCol.theme.withAlpha(knobCol.theme.accentColor, 0.22)
                border.width: 1
                border.color: knobCol.theme.withAlpha(knobCol.theme.accentColor, 0.65)

                Text {
                    id: hwStdLabel
                    anchors.centerIn: parent
                    text: knobCol.isUpmixDefault ? "★ UPMIX" : "★ STD"
                    font.pixelSize: 8
                    font.weight: Font.Bold
                    color: knobCol.theme.accentColor
                }
            }

            Rectangle {
                visible: knobCol.isMuted
                Layout.preferredHeight: 15
                Layout.preferredWidth: hwMuteLabel.implicitWidth + 8
                radius: 7
                color: knobCol.theme.withAlpha(knobCol.theme.muteColor, 0.24)
                border.width: 1
                border.color: knobCol.theme.withAlpha(knobCol.theme.muteColor, 0.70)

                Text {
                    id: hwMuteLabel
                    anchors.centerIn: parent
                    text: "🔇"
                    font.pixelSize: 8
                    font.weight: Font.Bold
                    color: knobCol.theme.muteColor
                }
            }

            Rectangle {
                visible: knobCol.isPlaying
                Layout.preferredWidth: 7
                Layout.preferredHeight: 7
                radius: 4
                color: knobCol.theme.vuColorForPeak(knobCol.livePeak)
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
                property real peakHold: knobCol.livePeakHold
                property color accent: knobCol.theme.accentColor
                property color streaming: knobCol.theme.streamingColor
                property color muteCol: knobCol.theme.muteColor
                property color txtCol: knobCol.theme.textColor

                onRatioChanged: requestPaint()
                onMutedChanged: requestPaint()
                onHighlightedChanged: requestPaint()
                onIsDefChanged: requestPaint()
                onPeakChanged: requestPaint()
                onPeakHoldChanged: requestPaint()
                onAccentChanged: requestPaint()
                onStreamingChanged: requestPaint()
                onMuteColChanged: requestPaint()
                onTxtColChanged: requestPaint()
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

                    // Outer dual-layer studio VU ring:
                    // 1) Back layer: subtle semi-transparent peak-hold trail + peak tip dot
                    if (!muted && peakHold > 0.02) {
                        const holdClamped = Math.min(1.0, peakHold);
                        const holdEnd = startAngle + sweep * holdClamped;
                        const holdColor = knobCol.theme.vuColorForPeak(holdClamped);
                        ctx.beginPath();
                        ctx.arc(cx, cy, r + 4, startAngle, holdEnd, false);
                        ctx.lineWidth = 2.2;
                        ctx.lineCap = "round";
                        ctx.strokeStyle = knobCol.theme.withAlpha(holdColor, 0.30);
                        ctx.stroke();

                        // Crisp peak-hold tip marker
                        const tx = cx + Math.cos(holdEnd) * (r + 4);
                        const ty = cy + Math.sin(holdEnd) * (r + 4);
                        ctx.beginPath();
                        ctx.arc(tx, ty, 1.5, 0, Math.PI * 2, false);
                        ctx.fillStyle = knobCol.theme.withAlpha(holdColor, 0.85);
                        ctx.fill();
                    }

                    // 2) Front layer: snappy live audio VU ring
                    if (!muted && peak > 0.02) {
                        const vuEnd = startAngle + sweep * Math.min(1.0, peak);
                        ctx.beginPath();
                        ctx.arc(cx, cy, r + 4, startAngle, vuEnd, false);
                        ctx.lineWidth = 2.2;
                        ctx.lineCap = "round";
                        ctx.strokeStyle = knobCol.theme.vuColorForPeak(peak);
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
                            ? knobCol.theme.withAlpha(knobCol.theme.muteColor, 0.55)
                            : (highlighted ? knobCol.theme.accentColor : (isDef ? knobCol.theme.streamingColor : "rgba(220, 223, 228, 0.55)"));
                        ctx.stroke();
                    }

                    // Inner rotary dial cap
                    ctx.beginPath();
                    ctx.arc(cx, cy, r - 8, 0, Math.PI * 2, false);
                    ctx.fillStyle = "rgba(255, 255, 255, 0.05)";
                    ctx.fill();
                    ctx.lineWidth = 1;
                    ctx.strokeStyle = highlighted
                        ? knobCol.theme.withAlpha(knobCol.theme.accentColor, 0.45)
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
                        ? knobCol.theme.muteColor
                        : (highlighted ? knobCol.theme.peakCapColor : knobCol.theme.textColor);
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
                    ? knobCol.theme.mutedTextColor
                    : (knobCol.isMuted
                        ? knobCol.theme.muteColor
                        : (knobCol.isHighlighted ? knobCol.theme.accentColor : knobCol.theme.textColor))
            }
        }

        // Hardware sink label
        Text {
            Layout.fillWidth: true
            text: knobCol.displayName
            font.pixelSize: 10
            font.weight: knobCol.isHighlighted || knobCol.isDefault ? Font.DemiBold : Font.Normal
            color: knobCol.isMuted ? knobCol.theme.mutedTextColor : knobCol.theme.textColor
            horizontalAlignment: Text.AlignHCenter
            maximumLineCount: 2
            wrapMode: Text.Wrap
            elide: Text.ElideRight
        }
    }
}
