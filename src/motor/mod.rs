pub mod battery_info;
pub mod bbs_fw;
pub mod client;

pub mod bafang_can;
pub mod bafang_uart;
pub mod mode;
mod status;
pub mod tongsheng;
mod uart_support;
#[cfg(target_arch = "arm")]
pub mod worker;
pub(crate) use uart_support::circumference as uart_wheel_circumference;
