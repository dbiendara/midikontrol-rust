import QtQuick
import QtQuick.Layouts

// Single nanoKONTROL2 Vertical Fader channel column (Ch 1..8 / CC 0..7)
Rectangle {
    id: faderCol

    required property var slot
    required property var theme
    required property var audio
    required property var peaks
    required property bool isDesktopWidget
    required property string activeKind
    required property string activeTarget

    readonly property var node: slot.node
    readonly property bool isAssigned: node !== null
    readonly property bool isSource: isAssigned && !node.isSink
    readonly property bool isHighlighted: {
        if (faderCol.isDesktopWidget || !isAssigned || !faderCol.activeTarget) return false;
        if (isSource) {
            if (faderCol.activeKind !== "source" && faderCol.activeKind !== "source_monitor") return false;
        } else {
            if (faderCol.activeKind !== "virtual_sink"
                && faderCol.activeKind !== "routing_pick"
                && faderCol.activeKind !== "routing_applied") {
                return false;
            }
        }
        return faderCol.audio.matchesSinkTarget(node.name, faderCol.activeTarget);
    }
    readonly property var fallbackState: isAssigned ? (faderCol.audio.sourceStates[node.name || ""] || null) : null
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
    readonly property real livePeak: isAssigned ? (faderCol.peaks.sinkPeaks[node.id] || 0.0) : 0.0
    readonly property real livePeakHold: isAssigned ? (faderCol.peaks.sinkPeakHolds[node.id] || 0.0) : 0.0
    readonly property bool isPlaying: isAssigned && !!faderCol.peaks.sinkPlaying[node.id] && !isMuted
    readonly property string displayName: isAssigned
        ? faderCol.audio.sinkDisplayName(node, isSource ? "Mikrofon" : "Kanal")
        : (slot.configuredLabel.length > 0 ? slot.configuredLabel : ("Ch " + slot.channel))
    readonly property bool isMonitorBus: slot.mapping !== null && slot.mapping.type === "MonitorVolume"
    readonly property string routeTag: isAssigned
        ? (isSource
            ? "🎙️ INPUT"
            : (isMonitorBus
                ? ("🎧 → " + (faderCol.audio.primaryMonitorSink.length > 0 ? faderCol.audio.hardwareSinkLabelByName(faderCol.audio.primaryMonitorSink) : "STD"))
                : faderCol.audio.virtualSinkRouteTag(node.name)))
        : "frei"
    readonly property bool isSurround: isAssigned && !isSource && faderCol.audio.isSurroundVirtualSink(node.name)

    Layout.preferredWidth: 104
    Layout.preferredHeight: 214
    implicitWidth: 104
    implicitHeight: 214
    opacity: isAssigned ? 1.0 : 0.35
    radius: 12
    color: isMuted
        ? faderCol.theme.withAlpha(faderCol.theme.muteColor, 0.10)
        : (isHighlighted
            ? faderCol.theme.withAlpha(faderCol.theme.accentColor, 0.14)
            : Qt.rgba(1.0, 1.0, 1.0, 0.025))
    border.width: 1
    border.color: isMuted
        ? faderCol.theme.withAlpha(faderCol.theme.muteColor, 0.55)
        : (isHighlighted
            ? faderCol.theme.withAlpha(faderCol.theme.accentColor, 0.65)
            : Qt.rgba(1.0, 1.0, 1.0, 0.05))

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: 9
        spacing: 5

        // Top status badges: 5.1 / Muted / Active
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
                color: faderCol.theme.withAlpha(faderCol.theme.accentColor, 0.20)
                border.width: 1
                border.color: faderCol.theme.withAlpha(faderCol.theme.accentColor, 0.65)

                Text {
                    id: fSurroundLabel
                    anchors.centerIn: parent
                    text: "5.1"
                    font.pixelSize: 8
                    font.weight: Font.Bold
                    color: faderCol.theme.accentColor
                }
            }

            Rectangle {
                visible: faderCol.isMuted
                Layout.preferredHeight: 15
                Layout.preferredWidth: fMuteLabel.implicitWidth + 8
                radius: 7
                color: faderCol.theme.withAlpha(faderCol.theme.muteColor, 0.24)
                border.width: 1
                border.color: faderCol.theme.withAlpha(faderCol.theme.muteColor, 0.70)

                Text {
                    id: fMuteLabel
                    anchors.centerIn: parent
                    text: "🔇 STUMM"
                    font.pixelSize: 8
                    font.weight: Font.Bold
                    color: faderCol.theme.muteColor
                }
            }

            Rectangle {
                visible: faderCol.isPlaying
                Layout.preferredHeight: 15
                Layout.preferredWidth: fPlayRow.implicitWidth + 8
                radius: 7
                color: faderCol.theme.withAlpha(faderCol.theme.activeGreen, 0.20)
                border.width: 1
                border.color: faderCol.theme.withAlpha(faderCol.theme.activeGreen, 0.65)

                RowLayout {
                    id: fPlayRow
                    anchors.centerIn: parent
                    spacing: 3

                    Rectangle {
                        Layout.preferredWidth: 5
                        Layout.preferredHeight: 5
                        radius: 3
                        color: faderCol.theme.activeGreen
                    }

                    Text {
                        text: "AKTIV"
                        font.pixelSize: 8
                        font.weight: Font.Bold
                        color: faderCol.theme.activeGreen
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
                ? faderCol.theme.mutedTextColor
                : (faderCol.isMuted
                    ? faderCol.theme.muteColor
                    : (faderCol.isHighlighted ? faderCol.theme.accentColor : faderCol.theme.textColor))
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
                            ? faderCol.theme.withAlpha(faderCol.theme.muteColor, 0.50)
                            : (faderCol.isHighlighted ? faderCol.theme.accentColor : faderCol.theme.streamingColor)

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
                        ? faderCol.theme.muteColor
                        : (faderCol.isHighlighted ? faderCol.theme.peakCapColor : "#d8dce3")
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
                        color: faderCol.isHighlighted ? faderCol.theme.accentColor : Qt.rgba(0, 0, 0, 0.40)
                    }
                }
            }

            // Dual-layer studio VU meter (back: semi-transparent peak-hold + cap, front: fast live bar)
            Rectangle {
                id: vuTrack
                Layout.fillHeight: true
                Layout.preferredWidth: 5
                Layout.topMargin: 5
                Layout.bottomMargin: 5
                radius: 3
                color: Qt.rgba(1.0, 1.0, 1.0, 0.06)
                clip: true

                // Back layer: subtle peak-hold bar that lingers briefly and glides down slowly
                Rectangle {
                    id: vuPeakHoldBar
                    anchors.left: parent.left
                    anchors.right: parent.right
                    anchors.bottom: parent.bottom
                    radius: 3
                    height: faderCol.isMuted ? 0 : Math.max(0, Math.min(1.0, faderCol.livePeakHold)) * parent.height
                    color: faderCol.theme.withAlpha(faderCol.theme.vuColorForPeak(faderCol.livePeakHold), 0.30)

                    // Crisp 2px peak-hold cap at the top edge
                    Rectangle {
                        visible: !faderCol.isMuted && faderCol.livePeakHold > 0.02
                        anchors.left: parent.left
                        anchors.right: parent.right
                        anchors.top: parent.top
                        height: 2
                        radius: 1
                        color: faderCol.theme.withAlpha(faderCol.theme.vuColorForPeak(faderCol.livePeakHold), 0.85)
                    }
                }

                // Front layer: fast live audio VU bar
                Rectangle {
                    anchors.left: parent.left
                    anchors.right: parent.right
                    anchors.bottom: parent.bottom
                    radius: 3
                    height: faderCol.isMuted ? 0 : Math.max(0, Math.min(1.0, faderCol.livePeak)) * parent.height
                    color: faderCol.theme.vuColorForPeak(faderCol.livePeak)

                    Behavior on height {
                        NumberAnimation {
                            duration: 30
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
                color: faderCol.isMuted ? faderCol.theme.mutedTextColor : faderCol.theme.textColor
                horizontalAlignment: Text.AlignHCenter
                maximumLineCount: 1
                elide: Text.ElideRight
            }

            Text {
                Layout.fillWidth: true
                text: faderCol.routeTag
                font.pixelSize: 9
                font.family: "monospace"
                color: faderCol.theme.mutedTextColor
                horizontalAlignment: Text.AlignHCenter
                elide: Text.ElideRight
            }
        }
    }
}
