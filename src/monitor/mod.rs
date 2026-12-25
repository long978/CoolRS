pub(crate) mod cpu_temp;
mod gpu_vendor;
mod hwinfo;
mod sensors;
mod system;

pub use system::{Monitor, SystemSnapshot};
