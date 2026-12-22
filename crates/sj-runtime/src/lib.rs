pub mod bios;
pub mod bus;
pub mod card;
pub mod cpu;
pub mod dma;
pub mod frontend;
pub mod gamepad;
pub mod gx;
pub mod ipc;
pub mod math;
pub mod overlay;
pub mod ppu;
pub mod rtc;
pub mod savestate;
pub mod scheduler;
pub mod spi;
pub mod spu;
pub mod timer;

use std::sync::OnceLock;

#[inline]
pub fn trace_enabled() -> bool {
    static TRACE: OnceLock<bool> = OnceLock::new();
    *TRACE.get_or_init(|| std::env::var_os("SJ_TRACE").is_some())
}
