#[path = "../../src/motor/bafang_can/mod.rs"]
pub mod bafang_can;
#[path = "../../src/motor/client.rs"]
pub mod client;
#[path = "../../src/motor/bbs_fw/mod.rs"]
pub mod bbs_fw;
#[path = "../../src/motor/battery_info.rs"]
pub mod battery_info;

#[path = "../../src/motor/status.rs"]
pub mod status;

#[path = "../../src/motor/mode.rs"]
pub mod mode;

#[path = "../../src/motor/bafang_uart/mod.rs"]
pub mod bafang_uart;
#[path = "../../src/motor/tongsheng/mod.rs"]
pub mod tongsheng;
#[path = "../../src/motor/uart_support.rs"]
pub mod uart_support;
pub(crate) use uart_support::circumference as uart_wheel_circumference;
