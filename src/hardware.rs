//! Application hardware selection. The bootloader has no variant feature.
pub use ekd01_board::profile::Hardware;
#[cfg(all(feature = "board-can", feature = "board-uart"))]
compile_error!("Select exactly one hardware profile: board-can or board-uart");
#[cfg(not(any(feature = "board-can", feature = "board-uart")))]
compile_error!("Select a hardware profile: board-can or board-uart");
#[cfg(feature = "board-can")]
pub const HARDWARE: Hardware = Hardware::Can;
#[cfg(all(feature = "board-uart", not(feature = "board-can")))]
pub const HARDWARE: Hardware = Hardware::Uart;
