//! What the compositor imports as dma-bufs, for apps that hand GPU images over
//! (the browser tells its engine which layouts to paint in).

use wayland_client::{
    globals::{registry_queue_init, GlobalListContents},
    protocol::wl_registry,
    Connection, Dispatch, QueueHandle,
};
use wayland_protocols::wp::linux_dmabuf::zv1::client::zwp_linux_dmabuf_v1::{self, ZwpLinuxDmabufV1};

/// DRM fourcc of ARGB8888 (Wayland's and Ladybird's BGRA in memory).
pub const DRM_FORMAT_ARGB8888: u32 = u32::from_le_bytes(*b"AR24");

struct Query {
    format: u32,
    modifiers: Vec<u64>,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Query {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<ZwpLinuxDmabufV1, ()> for Query {
    fn event(state: &mut Self, _: &ZwpLinuxDmabufV1, event: zwp_linux_dmabuf_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let zwp_linux_dmabuf_v1::Event::Modifier { format, modifier_hi, modifier_lo } = event {
            if format == state.format {
                let m = ((modifier_hi as u64) << 32) | modifier_lo as u64;
                if !state.modifiers.contains(&m) {
                    state.modifiers.push(m);
                }
            }
        }
    }
}

/// The modifiers the compositor imports for `format` (linux-dmabuf v3), in
/// its order; empty without a compositor or linux-dmabuf. Uses a connection
/// of its own, so call it before [`crate::run`] if its answer shapes startup.
pub fn dmabuf_modifiers(format: u32) -> Vec<u64> {
    let Ok(conn) = Connection::connect_to_env() else { return Vec::new() };
    let Ok((globals, mut queue)) = registry_queue_init::<Query>(&conn) else { return Vec::new() };
    let qh = queue.handle();
    let Ok(dmabuf) = globals.bind::<ZwpLinuxDmabufV1, _, _>(&qh, 3..=3, ()) else { return Vec::new() };
    let mut q = Query { format, modifiers: Vec::new() };
    let _ = queue.roundtrip(&mut q);
    dmabuf.destroy();
    q.modifiers
}
