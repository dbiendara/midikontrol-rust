#!/bin/bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN_DIR="${HOME}/.local/bin"
CONFIG_DIR="${HOME}/.config/midicontrol"
QS_CONFIG_DIR="${HOME}/.config/quickshell/midikontrol-osd"
SYSTEMD_USER_DIR="${HOME}/.config/systemd/user"

mkdir -p "${BIN_DIR}" "${CONFIG_DIR}" "${QS_CONFIG_DIR}" "${SYSTEMD_USER_DIR}"

cd "${SCRIPT_DIR}"

echo "🔨 Baue midikontrol-rust in Release-Konfiguration..."
cargo build --release

echo "📦 Installiere Binary nach ${BIN_DIR}/..."
install -m 755 target/release/midikontrol-rust "${BIN_DIR}/midikontrol-rust"
ln -sf "${BIN_DIR}/midikontrol-rust" "${BIN_DIR}/midicontrol-rust"

echo "🎛️  Verlinke Config-GUI nach ${CONFIG_DIR}/config_gui.py..."
ln -sf "${SCRIPT_DIR}/config_gui.py" "${CONFIG_DIR}/config_gui.py"

echo "🖥️  Installiere Quickshell-OSD nach ${QS_CONFIG_DIR}/..."
if [ -L "${QS_CONFIG_DIR}/components" ]; then
    rm -f "${QS_CONFIG_DIR}/components"
fi
mkdir -p "${QS_CONFIG_DIR}/components"

# Veraltete QML-Symlinks entfernen (z. B. nach Umbenennung/Refactor)
for existing in "${QS_CONFIG_DIR}"/*.qml; do
    [ -L "${existing}" ] || continue
    base="$(basename "${existing}")"
    if [ ! -f "${SCRIPT_DIR}/quickshell/${base}" ]; then
        rm -f "${existing}"
    fi
done
for existing in "${QS_CONFIG_DIR}/components"/*.qml; do
    [ -L "${existing}" ] || continue
    base="$(basename "${existing}")"
    if [ ! -f "${SCRIPT_DIR}/quickshell/components/${base}" ]; then
        rm -f "${existing}"
    fi
done

for qml_file in "${SCRIPT_DIR}/quickshell"/*.qml; do
    [ -f "${qml_file}" ] || continue
    ln -sfn "${qml_file}" "${QS_CONFIG_DIR}/$(basename "${qml_file}")"
done
for qml_file in "${SCRIPT_DIR}/quickshell/components"/*.qml; do
    [ -f "${qml_file}" ] || continue
    ln -sfn "${qml_file}" "${QS_CONFIG_DIR}/components/$(basename "${qml_file}")"
done

echo "⚙️  Installiere und starte midicontrol-osd.service..."
install -m 644 "${SCRIPT_DIR}/quickshell/midicontrol-osd.service" "${SYSTEMD_USER_DIR}/midicontrol-osd.service"
systemctl --user daemon-reload
systemctl --user enable --now midicontrol-osd.service
systemctl --user restart midicontrol-osd.service

echo "🔄 Starte midicontrol.service neu..."
if systemctl --user list-unit-files | grep -q "midicontrol.service"; then
    systemctl --user restart midicontrol.service
    echo "✅ midicontrol.service erfolgreich neu gestartet!"
    systemctl --user status midicontrol.service --no-pager
else
    echo "⚠️  Hinweis: midicontrol.service wurde in systemctl --user nicht gefunden."
fi

systemctl --user status midicontrol-osd.service --no-pager
