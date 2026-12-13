//! PipeWire / PulseAudio control, virtual sinks, monitoring, 5.1 upmix, and routing.

mod cmd;
mod monitor;
mod parse;
mod routing;
mod upmix;
mod virtual_sinks;

pub use cmd::{
    get_sink_id_map, get_sink_inputs, is_device_muted, set_device_volume, toggle_device_mute,
};
pub use monitor::{
    is_source_monitored, sync_active_source_monitors, sync_monitor_bus, toggle_source_monitor,
};
pub use routing::{auto_route_apps, switch_default_sink};
pub use upmix::{is_upmix_active, toggle_upmix};
pub use virtual_sinks::{
    is_virtual_sink_emitting_audio, reroute_dynamic_loopbacks_to_default, sync_virtual_sinks,
    update_virtual_sink_routing,
};

// Keep the complete legacy `crate::audio::*` public surface available for callers & tests.
#[allow(unused_imports)]
pub use cmd::{get_default_sink, set_device_mute};
#[allow(unused_imports)]
pub use monitor::{pair_monitor_ports, set_source_monitor};
#[allow(unused_imports)]
pub use parse::{
    ModuleInfo, SinkInputInfo, parse_pw_links_for_source, parse_short_modules, parse_short_sinks,
    parse_sink_inputs,
};
#[allow(unused_imports)]
pub use routing::select_default_sink;
#[allow(unused_imports)]
pub use upmix::{SURROUND_51_SINK_NAME, UPMIX_SINK_NAME};
