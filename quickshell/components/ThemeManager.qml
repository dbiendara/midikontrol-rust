import QtQuick
import Quickshell
import Quickshell.Io

Scope {
    id: themeManager

    // Material-You / GlobalThemes-reactive palette
    // Priority: ~/.cache/midikontrol-osd-theme.json (Material You) -> ~/scripts/GlobalThemes/.active_theme -> Voxtype blue
    readonly property color defaultAccentColor: Qt.rgba(0.40, 0.78, 1.00, 1.0)
    property bool materialYouActive: false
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

    readonly property string materialYouThemePath: {
        const home = Quickshell.env("HOME");
        return (home && home.length > 0 ? home : "/home/dennis") + "/.cache/midikontrol-osd-theme.json";
    }

    readonly property string globalThemesDir: {
        const home = Quickshell.env("HOME");
        return (home && home.length > 0 ? home : "/home/dennis") + "/scripts/GlobalThemes";
    }

    function withAlpha(c, alpha) {
        return Qt.rgba(c.r, c.g, c.b, alpha);
    }

    // IEC 60268-18 color thresholds:
    //   > 0.93 (~ -2 dBFS): Red (true peak / near clipping)
    //   > 0.72 (~ -8 dBFS): Yellow (loud musical accents / beats)
    //   <= 0.72:            Green (normal listening level)
    function vuColorForPeak(visual) {
        if (visual > 0.93) return themeManager.activeHigh;
        if (visual > 0.72) return themeManager.activeMid;
        return themeManager.activeGreen;
    }

    function parseGlobalTheme(raw) {
        if (!raw || raw.trim().length === 0) return false;
        try {
            const theme = JSON.parse(raw);
            if (!theme) return false;
            const accent = (theme.osd_accent && String(theme.osd_accent).trim().length > 0)
                ? String(theme.osd_accent).trim()
                : ((theme.icon_color && String(theme.icon_color).trim().length > 0)
                    ? String(theme.icon_color).trim()
                    : "");
            themeManager.themeAccent = accent.length > 0 ? accent : themeManager.defaultAccentColor;
            themeManager.themeBgOverride = theme.osd_bg ? String(theme.osd_bg).trim() : "";
            themeManager.themeBorderOverride = theme.osd_border ? String(theme.osd_border).trim() : "";
            themeManager.themeSecondaryOverride = theme.osd_secondary ? String(theme.osd_secondary).trim() : "";
            themeManager.themeMuteOverride = theme.osd_mute ? String(theme.osd_mute).trim() : "";
            themeManager.themeTextOverride = theme.osd_text ? String(theme.osd_text).trim() : "";
            themeManager.themeMutedTextOverride = theme.osd_muted_text ? String(theme.osd_muted_text).trim() : "";
            return true;
        } catch (e) {
            console.warn("midikontrol-osd: failed to parse theme JSON:", e);
            return false;
        }
    }

    function reload() {
        materialYouThemeWatcher.reload();
        if (!themeManager.materialYouActive) {
            activeThemeWatcher.reload();
            if (themeJsonWatcher.path.length > 0) {
                themeJsonWatcher.reload();
            }
        }
    }

    // Watch Material You theme JSON (written by sync-starship-colors.py) with priority over GlobalThemes
    FileView {
        id: materialYouThemeWatcher
        path: themeManager.materialYouThemePath
        watchChanges: true
        printErrors: false
        onFileChanged: reload()
        onLoaded: {
            if (themeManager.parseGlobalTheme(text())) {
                themeManager.materialYouActive = true;
            } else {
                themeManager.materialYouActive = false;
                if (themeJsonWatcher.path.length > 0) themeJsonWatcher.reload();
            }
        }
        onLoadFailed: {
            themeManager.materialYouActive = false;
            if (themeJsonWatcher.path.length > 0) themeJsonWatcher.reload();
        }
    }

    // Watch GlobalThemes active theme marker and load the corresponding theme JSON live (fallback)
    FileView {
        id: activeThemeWatcher
        path: themeManager.globalThemesDir + "/.active_theme"
        watchChanges: true
        printErrors: false
        onFileChanged: reload()
        onLoaded: {
            const id = (text() || "").trim();
            if (id.length === 0) return;
            if (themeManager.activeThemeId === id) {
                if (!themeManager.materialYouActive) themeJsonWatcher.reload();
            } else {
                themeManager.activeThemeId = id;
            }
        }
    }

    FileView {
        id: themeJsonWatcher
        path: themeManager.activeThemeId.length > 0
            ? (themeManager.globalThemesDir + "/themes/" + themeManager.activeThemeId + ".json")
            : ""
        watchChanges: true
        printErrors: false
        onFileChanged: reload()
        onLoaded: {
            if (!themeManager.materialYouActive) {
                themeManager.parseGlobalTheme(text());
            }
        }
    }
}
