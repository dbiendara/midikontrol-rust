pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Layouts

// Reusable 8-channel nanoKONTROL2 mixer card (used for both the transient OSD overlay and the desktop widget)
Rectangle {
    id: card

    property bool isDesktopWidget: false
    required property var theme
    required property var audio
    required property var peaks
    property string activeKind: "sink"
    property string activeTarget: ""
    property string activeLabel: ""
    property var activeRouteTargets: []
    property int activePercent: -1
    property string activeDisplayValue: ""
    property bool activeMonitor: false
    property bool activeSourceInFaders: false

    width: Math.max(280, mainCol.implicitWidth + 32)
    height: mainCol.implicitHeight + 28
    radius: 16
    color: card.isDesktopWidget ? card.theme.withAlpha(card.theme.bgColor, 0.80) : card.theme.bgColor
    border.width: 1
    border.color: card.theme.borderColor

    ColumnLayout {
        id: mainCol
        anchors.centerIn: parent
        spacing: 10

        StatusBanner {
            theme: card.theme
            audio: card.audio
            isDesktopWidget: card.isDesktopWidget
            activeKind: card.activeKind
            activeLabel: card.activeLabel
            activeRouteTargets: card.activeRouteTargets
            activeMonitor: card.activeMonitor
        }

        // ============================================================
        // TOP ROW: All 8 nanoKONTROL2 Rotary Knobs (Ch 1..8 / CC 16..23)
        // ============================================================
        RowLayout {
            id: knobsRow
            Layout.alignment: Qt.AlignHCenter
            spacing: 8

            Repeater {
                model: card.audio.knobSlots

                KnobColumn {
                    required property var modelData
                    slot: modelData
                    theme: card.theme
                    audio: card.audio
                    peaks: card.peaks
                    isDesktopWidget: card.isDesktopWidget
                    activeKind: card.activeKind
                    activeTarget: card.activeTarget
                    activeRouteTargets: card.activeRouteTargets
                    activeMonitor: card.activeMonitor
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
                model: card.audio.faderSlots

                FaderColumn {
                    required property var modelData
                    slot: modelData
                    theme: card.theme
                    audio: card.audio
                    peaks: card.peaks
                    isDesktopWidget: card.isDesktopWidget
                    activeKind: card.activeKind
                    activeTarget: card.activeTarget
                }
            }
        }

        // Fallback horizontal strip only if an unmapped source volume was triggered
        SliderStrip {
            visible: !card.isDesktopWidget
                && card.activeKind === "source"
                && !card.activeSourceInFaders
                && card.activeLabel.length > 0
                && card.activePercent >= 0
            theme: card.theme
            icon: "🎙️"
            label: card.activeLabel
            percent: card.activePercent
            valueText: card.activePercent + "%"
            stripHeight: 34
            fillBgColor: Qt.rgba(1.0, 1.0, 1.0, 0.04)
            stripBorderColor: card.theme.withAlpha(card.theme.accentColor, 0.30)
            labelMaxWidth: 120
            barHeight: 6
            barRadius: 3
            trackColor: Qt.rgba(1.0, 1.0, 1.0, 0.09)
            animationDuration: 60
            valueFontWeight: Font.DemiBold
        }

        // Horizontal bar strip for generic SliderCommand controls (Blur, Dim, Opacity, etc.)
        SliderStrip {
            visible: !card.isDesktopWidget
                && card.activeKind === "slider_command"
                && card.activeLabel.length > 0
                && card.activePercent >= 0
            theme: card.theme
            icon: "🎛️"
            label: card.activeLabel
            percent: card.activePercent
            valueText: card.activeDisplayValue.length > 0 ? card.activeDisplayValue : (card.activePercent + "%")
            stripHeight: 36
            fillBgColor: card.theme.withAlpha(card.theme.accentColor, 0.12)
            stripBorderColor: card.theme.withAlpha(card.theme.accentColor, 0.45)
            labelMaxWidth: 150
            barHeight: 7
            barRadius: 4
            trackColor: Qt.rgba(1.0, 1.0, 1.0, 0.10)
            animationDuration: 45
            valueFontWeight: Font.Bold
        }
    }
}
