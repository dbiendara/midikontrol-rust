use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SinkInputInfo {
    pub id: u32,
    pub sink: Option<u32>,
    pub owner_module: Option<u32>,
    pub corked: bool,
    pub text: String,
}

impl SinkInputInfo {
    #[must_use]
    pub fn is_midikontrol_loopback(&self) -> bool {
        self.text.contains("midikontrol.loopback")
            || self.text.contains("midikontrol.monitor")
            || self.text.contains("application.name = \"midikontrol\"")
    }

    #[cfg(test)]
    #[must_use]
    pub fn is_dynamic_loopback(&self) -> bool {
        self.is_midikontrol_loopback()
            && (self.text.contains("midikontrol.routing = \"dynamic\"")
                || self.text.contains("midikontrol.routing=dynamic"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleInfo {
    pub id: u32,
    pub name: String,
    pub args: String,
}

pub(super) fn escape_proplist_value(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Extract the value of a `key=value` token from a PulseAudio/PipeWire module argument string.
#[must_use]
pub(super) fn extract_arg_value<'a>(args: &'a str, key: &str) -> Option<&'a str> {
    args.split_whitespace().find_map(|token| {
        token
            .strip_prefix(key)
            .and_then(|rest| rest.strip_prefix('='))
            .map(|val| val.trim_matches('"'))
    })
}

/// Check whether `args` contains a whitespace-delimited token matching `{prefix}{value}`.
#[must_use]
pub(super) fn args_has_token(args: &str, prefix: &str, value: &str) -> bool {
    args.split_whitespace()
        .any(|tok| tok.strip_prefix(prefix) == Some(value))
}

#[must_use]
pub(super) fn sink_matches_target(sink_name: &str, target: &str) -> bool {
    !sink_name.is_empty()
        && !target.is_empty()
        && (sink_name == target || sink_name.starts_with(target) || target.starts_with(sink_name))
}

/// Resolve a configured sink target (which may be a prefix such as `hdmi-stereo`) to the exact
/// currently active PipeWire sink name (e.g. `hdmi-stereo-extra3`) if available.
#[must_use]
pub(super) fn resolve_live_sink_name<'a>(
    target: &'a str,
    sink_ids: &'a HashMap<String, u32>,
) -> &'a str {
    if sink_ids.contains_key(target) {
        return target;
    }
    sink_ids
        .keys()
        .find(|name| sink_matches_target(name, target))
        .map_or(target, String::as_str)
}

/// Parse `pactl list short modules` output into structured entries.
#[must_use]
pub fn parse_short_modules(output: &str) -> Vec<ModuleInfo> {
    output
        .lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, '\t');
            let id = parts.next()?.trim().parse::<u32>().ok()?;
            let name = parts.next()?.trim().to_string();
            let args = parts.next().unwrap_or("").trim().to_string();
            Some(ModuleInfo { id, name, args })
        })
        .collect()
}

/// Parse `pactl list short sinks` into a map of `sink_name -> sink_id`.
#[must_use]
pub fn parse_short_sinks(output: &str) -> HashMap<String, u32> {
    output
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let id = parts.next()?.parse::<u32>().ok()?;
            let name = parts.next()?.to_string();
            Some((name, id))
        })
        .collect()
}

struct PendingSinkInput {
    id: u32,
    sink: Option<u32>,
    owner_module: Option<u32>,
    corked: bool,
    text: String,
}

impl PendingSinkInput {
    fn new(id: u32) -> Self {
        Self {
            id,
            sink: None,
            owner_module: None,
            corked: false,
            text: String::new(),
        }
    }

    fn finish(self) -> SinkInputInfo {
        SinkInputInfo {
            id: self.id,
            sink: self.sink,
            owner_module: self.owner_module,
            corked: self.corked,
            text: self.text.to_lowercase(),
        }
    }
}

/// Parse `pactl list sink-inputs` output into structured entries.
#[must_use]
pub fn parse_sink_inputs(output: &str) -> Vec<SinkInputInfo> {
    let mut result = Vec::new();
    let mut current: Option<PendingSinkInput> = None;

    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(id_str) = trimmed.strip_prefix("Sink Input #") {
            if let Some(entry) = current.take() {
                result.push(entry.finish());
            }
            current = id_str.parse().ok().map(PendingSinkInput::new);
        } else if let Some(entry) = current.as_mut() {
            if let Some(sink_str) = trimmed.strip_prefix("Sink:") {
                entry.sink = sink_str.trim().parse().ok();
            } else if let Some(mod_str) = trimmed.strip_prefix("Owner Module:") {
                entry.owner_module = mod_str.trim().parse().ok();
            } else if trimmed.starts_with("Corked:") {
                entry.corked = trimmed.contains("yes");
            }
            entry.text.push_str(line);
            entry.text.push('\n');
        }
    }

    if let Some(entry) = current {
        result.push(entry.finish());
    }

    result
}

/// Parse `pw-link -l` output and return all outgoing links `(src_port, dst_port)` from `source_name`
/// to any sink playback port (`:playback_`), ignoring recording applications (`:input_`).
#[must_use]
pub fn parse_pw_links_for_source(output: &str, source_name: &str) -> Vec<(String, String)> {
    let src_prefix = format!("{source_name}:");
    let mut links = Vec::new();
    let mut current_port: Option<&str> = None;

    for line in output.lines() {
        if !line.starts_with(char::is_whitespace) {
            let trimmed = line.trim();
            current_port = trimmed.starts_with(&src_prefix).then_some(trimmed);
        } else if let Some(src_port) = current_port
            && let Some(dst_port) = line.trim().strip_prefix("|->")
        {
            let dst = dst_port.trim();
            if dst.contains(":playback_") {
                links.push((src_port.to_string(), dst.to_string()));
            }
        }
    }

    links
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_SINK_INPUTS: &str = "\
Sink Input #42
\tDriver: PipeWire
\tSink: 55
\tOwner Module: 700
\tCorked: no
\tMute: yes
\tProperties:
\t\tapplication.name = \"Spotify\"

Sink Input #99
\tDriver: PipeWire
\tSink: 56
\tCorked: yes
\tMute: no
\tProperties:
\t\tapplication.name = \"Vivaldi\"

Sink Input #101
\tDriver: PipeWire
\tSink: 1
\tOwner Module: 536870913
\tCorked: no
\tMute: no
\tProperties:
\t\tapplication.name = \"MidiKontrol\"
\t\tmidikontrol.loopback = \"mk_musik\"
\t\tmidikontrol.routing = \"dynamic\"
";

    #[test]
    fn test_parse_sink_inputs() {
        let inputs = parse_sink_inputs(SAMPLE_SINK_INPUTS);
        assert_eq!(inputs.len(), 3);

        assert_eq!(inputs[0].id, 42);
        assert_eq!(inputs[0].sink, Some(55));
        assert_eq!(inputs[0].owner_module, Some(700));
        assert!(!inputs[0].corked);
        assert!(!inputs[0].is_midikontrol_loopback());

        assert_eq!(inputs[1].id, 99);
        assert_eq!(inputs[1].sink, Some(56));
        assert_eq!(inputs[1].owner_module, None);
        assert!(inputs[1].corked);

        assert_eq!(inputs[2].id, 101);
        assert_eq!(inputs[2].owner_module, Some(536870913));
        assert!(inputs[2].is_midikontrol_loopback());
        assert!(inputs[2].is_dynamic_loopback());
    }

    #[test]
    fn test_parse_sink_inputs_skips_malformed_header() {
        let input = "\
Sink Input #not-a-number
\tSink: 12
Sink Input #7
\tSink: 33
\tCorked: no
";
        let parsed = parse_sink_inputs(input);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].id, 7);
        assert_eq!(parsed[0].sink, Some(33));
    }

    #[test]
    fn test_parse_short_modules_and_extract() {
        let out = "\
536870912\tmodule-null-sink\tsink_name=mk_musik sink_properties=device.description=\"Musik\" midikontrol.virtual=true
536870913\tmodule-loopback\tsource=mk_musik.monitor latency_msec=20
invalid_line_without_id
";
        let mods = parse_short_modules(out);
        assert_eq!(mods.len(), 2);
        assert_eq!(mods[0].id, 536870912);
        assert_eq!(
            extract_arg_value(&mods[0].args, "sink_name"),
            Some("mk_musik")
        );
        assert_eq!(extract_arg_value(&mods[0].args, "missing"), None);
        assert_eq!(
            extract_arg_value(&mods[1].args, "source"),
            Some("mk_musik.monitor")
        );
    }

    #[test]
    fn test_parse_short_sinks() {
        let out = "\
1\talsa_output.pci.analog-stereo\tPipeWire\ts32le 2ch 48000Hz\tRUNNING
bad\tignored_sink
42\tmk_musik\tPipeWire\tfloat32le 2ch 48000Hz\tIDLE
";
        let map = parse_short_sinks(out);
        assert_eq!(map.len(), 2);
        assert_eq!(map.get("alsa_output.pci.analog-stereo"), Some(&1));
        assert_eq!(map.get("mk_musik"), Some(&42));
    }

    #[test]
    fn test_escape_proplist_value_and_args_has_token() {
        assert_eq!(escape_proplist_value(r#"A "B" \ C"#), r#"A \"B\" \\ C"#);
        let args = "source=mk.monitor midikontrol.loopback=mk_musik midikontrol.routing=dynamic";
        assert!(args_has_token(args, "midikontrol.loopback=", "mk_musik"));
        assert!(!args_has_token(args, "midikontrol.loopback=", "mk_mus"));
    }

    #[test]
    fn test_parse_pw_links_for_source() {
        let pw_out = "\
easyeffects_source:capture_FL
  |-> discord:input_FL
  |-> alsa_output.usb:playback_FL
easyeffects_source:capture_FR
  |-> alsa_output.usb:playback_FR
alsa_output.usb:playback_FL
  |<- easyeffects_source:capture_FL
";
        let links = parse_pw_links_for_source(pw_out, "easyeffects_source");
        assert_eq!(
            links,
            vec![
                (
                    "easyeffects_source:capture_FL".to_string(),
                    "alsa_output.usb:playback_FL".to_string()
                ),
                (
                    "easyeffects_source:capture_FR".to_string(),
                    "alsa_output.usb:playback_FR".to_string()
                ),
            ]
        );
        assert!(parse_pw_links_for_source(pw_out, "other_source").is_empty());
    }

    #[test]
    fn test_resolve_live_sink_name_prefix_match() {
        let mut sink_ids = HashMap::new();
        sink_ids.insert(
            "alsa_output.pci-0000_0b_00.1.hdmi-stereo-extra3".to_string(),
            525573,
        );
        sink_ids.insert("alsa_output.pci-0000_0d_00.4.analog-stereo".to_string(), 73);

        assert_eq!(
            resolve_live_sink_name("alsa_output.pci-0000_0b_00.1.hdmi-stereo", &sink_ids),
            "alsa_output.pci-0000_0b_00.1.hdmi-stereo-extra3"
        );
        assert_eq!(
            resolve_live_sink_name("alsa_output.pci-0000_0d_00.4.analog-stereo", &sink_ids),
            "alsa_output.pci-0000_0d_00.4.analog-stereo"
        );
        assert_eq!(
            resolve_live_sink_name("alsa_output.missing", &sink_ids),
            "alsa_output.missing"
        );
        assert!(!sink_matches_target("", "alsa_output.pci"));
        assert!(!sink_matches_target("alsa_output.pci", ""));
    }
}
