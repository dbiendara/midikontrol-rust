import QtQuick
import QtQuick.Layouts

// Reusable horizontal bar strip (used for unmapped source fallback and generic SliderCommand controls)
Rectangle {
    id: strip

    required property var theme
    required property string icon
    required property string label
    required property int percent
    property string valueText: strip.percent + "%"
    property int stripHeight: 34
    property color fillBgColor: Qt.rgba(1.0, 1.0, 1.0, 0.04)
    property color stripBorderColor: strip.theme.withAlpha(strip.theme.accentColor, 0.30)
    property int labelMaxWidth: 120
    property int barHeight: 6
    property int barRadius: 3
    property color trackColor: Qt.rgba(1.0, 1.0, 1.0, 0.09)
    property int animationDuration: 60
    property int valueFontWeight: Font.DemiBold

    Layout.fillWidth: true
    Layout.preferredHeight: strip.stripHeight
    radius: 10
    color: strip.fillBgColor
    border.width: 1
    border.color: strip.stripBorderColor

    RowLayout {
        anchors.fill: parent
        anchors.leftMargin: 12
        anchors.rightMargin: 12
        spacing: 10

        Text {
            text: strip.icon
            font.pixelSize: 13
        }

        Text {
            text: strip.label
            font.pixelSize: 12
            font.weight: Font.DemiBold
            color: strip.theme.textColor
            elide: Text.ElideRight
            Layout.maximumWidth: strip.labelMaxWidth
        }

        Rectangle {
            Layout.fillWidth: true
            Layout.preferredHeight: strip.barHeight
            radius: strip.barRadius
            color: strip.trackColor
            clip: true

            Rectangle {
                height: parent.height
                radius: strip.barRadius
                width: Math.max(0, Math.min(100, strip.percent)) / 100.0 * parent.width
                color: strip.theme.accentColor

                Behavior on width {
                    NumberAnimation {
                        duration: strip.animationDuration
                        easing.type: Easing.OutQuad
                    }
                }
            }
        }

        Text {
            text: strip.valueText
            font.pixelSize: 12
            font.weight: strip.valueFontWeight
            font.family: "monospace"
            color: strip.theme.accentColor
        }
    }
}
