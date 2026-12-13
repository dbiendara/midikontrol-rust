import QtQuick
import QtQuick.Layouts
import Quickshell.Services.Pipewire

// Compact header banner shown for default-sink switch, live routing, monitor mode, upmix toggle, or command trigger
Rectangle {
    id: banner

    required property var theme
    required property var audio
    required property bool isDesktopWidget
    required property string activeKind
    required property string activeLabel
    required property var activeRouteTargets
    required property bool activeMonitor

    visible: !banner.isDesktopWidget && (banner.activeKind === "defaultsink"
        || banner.activeKind === "upmix_toggle"
        || banner.activeKind === "routing_pick"
        || banner.activeKind === "routing_applied"
        || banner.activeKind === "source_monitor"
        || (banner.activeKind === "command" && banner.activeLabel.length > 0))
    Layout.fillWidth: true
    Layout.preferredHeight: 30
    radius: 9
    color: banner.activeKind === "source_monitor" && banner.activeMonitor
        ? banner.theme.withAlpha(banner.theme.muteColor, 0.22)
        : banner.theme.withAlpha(banner.theme.accentColor, banner.activeKind === "routing_pick" ? 0.22 : 0.14)
    border.width: 1
    border.color: banner.activeKind === "source_monitor" && banner.activeMonitor
        ? banner.theme.withAlpha(banner.theme.muteColor, 0.75)
        : banner.theme.withAlpha(banner.theme.accentColor, banner.activeKind === "routing_pick" ? 0.75 : 0.45)

    RowLayout {
        anchors.fill: parent
        anchors.leftMargin: 12
        anchors.rightMargin: 12
        spacing: 8

        Text {
            text: {
                if (banner.activeKind === "routing_pick") {
                    return "🔀 Ausgang für „" + banner.activeLabel + "“:";
                }
                if (banner.activeKind === "routing_applied") {
                    return "✓ " + banner.activeLabel + " →";
                }
                if (banner.activeKind === "source_monitor") {
                    return banner.activeMonitor ? "🎧 Monitor AN:" : "🎧 Monitor AUS:";
                }
                if (banner.activeKind === "upmix_toggle") {
                    return banner.activeMonitor ? "🔊 5.1 Upmix AN:" : "🔈 5.1 Upmix AUS:";
                }
                if (banner.activeKind === "command") {
                    return "⚡ Aktion:";
                }
                return "★ Standard-Ausgang:";
            }
            font.pixelSize: 11
            font.weight: Font.DemiBold
            color: banner.activeKind === "source_monitor" && banner.activeMonitor
                ? banner.theme.muteColor
                : banner.theme.accentColor
        }

        Text {
            readonly property string bannerValue: {
                if (banner.activeKind === "routing_pick") {
                    return banner.audio.formatRouteTargets(banner.activeRouteTargets) + "  ·  Knob = An/Aus · S = Fertig";
                }
                if (banner.activeKind === "routing_applied") {
                    return banner.audio.formatRouteTargets(banner.activeRouteTargets);
                }
                if (banner.activeKind === "source_monitor") {
                    const srcName = banner.activeLabel.length > 0 ? banner.activeLabel : "Mikrofon";
                    if (banner.activeMonitor) {
                        return srcName + " → " + banner.audio.formatRouteTargets(banner.activeRouteTargets);
                    }
                    return srcName;
                }
                if (banner.activeKind === "upmix_toggle") {
                    if (banner.activeMonitor) {
                        return "Stereo → 5.1 Surround";
                    }
                    if (banner.activeLabel && banner.activeLabel.length > 0) {
                        return "→ " + banner.activeLabel;
                    }
                    return "→ " + banner.audio.sinkDisplayName(Pipewire.defaultAudioSink, "");
                }
                if (banner.activeKind === "command") {
                    return banner.activeLabel;
                }
                if (banner.activeLabel && banner.activeLabel.length > 0) return banner.activeLabel;
                return banner.audio.sinkDisplayName(Pipewire.defaultAudioSink, "");
            }
            text: bannerValue
            font.pixelSize: 12
            font.weight: Font.Bold
            color: banner.theme.textColor
            elide: Text.ElideRight
            Layout.fillWidth: true
        }
    }
}
