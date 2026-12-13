pragma ComponentBehavior: Bound
import QtQuick
import Quickshell
import Quickshell.Io
import Quickshell.Wayland
import "components"

ShellRoot {
    id: root

    // Whether the OSD is currently requested to be visible (drives fade in/out)
    property bool osdVisible: false
    // Persistent click-through desktop widget on the wallpaper (WlrLayer.Bottom, primary screen, bottom-left)
    // Disabled by default on boot; can still be toggled on demand via IPC (`toggleWidget` / `showWidget`).
    property bool desktopWidgetEnabled: false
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
    property string activeDisplayValue: ""
    property bool activeMonitor: false
    property bool _triggerInitialized: false
    property double _lastTriggerTs: 0

    readonly property bool activeSourceInFaders: {
        if (root.activeKind !== "source" || !root.activeTarget) return false;
        const nodes = audioModel.faderNodes;
        for (let i = 0; i < nodes.length; i++) {
            const node = nodes[i];
            if (node && !node.isSink && audioModel.matchesSinkTarget(node.name, root.activeTarget)) {
                return true;
            }
        }
        return false;
    }

    readonly property string triggerFilePath: {
        const xdg = Quickshell.env("XDG_RUNTIME_DIR");
        const base = (xdg && xdg.length > 0) ? xdg : "/tmp";
        return base + "/midikontrol-osd/trigger.json";
    }

    ThemeManager {
        id: themeManager
    }

    AudioModel {
        id: audioModel
        onDefaultSinkSwitched: (sinkName, displayLabel) => {
            root.triggerOsd("defaultsink", sinkName, displayLabel, -1);
        }
    }

    PeakMeterService {
        id: peakService
        audio: audioModel
        osdVisible: root.osdVisible
        outputPeaksActive: root.outputPeaksActive
    }

    Timer {
        id: hideTimer
        interval: 3200
        repeat: false
        onTriggered: root.osdVisible = false
    }

    function triggerOsd(kind, target, label, percent, routeTargets, timeoutMs, monitorActive, displayValue) {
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
        root.activeDisplayValue = displayValue || "";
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
                const displayValue = payload.display_value || "";
                if (kind === "source" && target.length > 0) {
                    const volOpt = percent >= 0 ? (percent / 100.0) : null;
                    const mutedOpt = (payload.muted !== undefined && payload.muted !== null) ? !!payload.muted : null;
                    if (volOpt !== null || mutedOpt !== null) {
                        audioModel.updateSourceState(target, volOpt, mutedOpt);
                    }
                }
                root.triggerOsd(kind, target, label, percent, routeTargets, timeoutMs, monitorActive, displayValue);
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
            themeManager.reload();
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
                theme: themeManager
                audio: audioModel
                peaks: peakService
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
                bottom: true
            }

            margins.bottom: Math.max(8, Math.round(modelData.height * 0.28 - card.height / 2) - 20)

            WlrLayershell.layer: WlrLayer.Overlay
            WlrLayershell.keyboardFocus: WlrKeyboardFocus.None
            WlrLayershell.namespace: "midikontrol-osd"
            exclusionMode: ExclusionMode.Ignore
            color: "transparent"

            // Click-through across the whole transparent overlay
            mask: Region {}

            implicitWidth: card.width + 24
            implicitHeight: card.height + 24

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
                    theme: themeManager
                    audio: audioModel
                    peaks: peakService
                    activeKind: root.activeKind
                    activeTarget: root.activeTarget
                    activeLabel: root.activeLabel
                    activeRouteTargets: root.activeRouteTargets
                    activePercent: root.activePercent
                    activeDisplayValue: root.activeDisplayValue
                    activeMonitor: root.activeMonitor
                    activeSourceInFaders: root.activeSourceInFaders

                    // Horizontally centered inside the compact overlay window
                    x: Math.round((parent.width - width) / 2)
                    y: 4 + (root.osdVisible ? 0 : 10)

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
