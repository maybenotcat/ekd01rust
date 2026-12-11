# EKD01 Rust Firmware

[![Build](https://github.com/maybenotcat/ekd01rust/actions/workflows/build.yml/badge.svg?branch=master&event=push)](https://github.com/maybenotcat/ekd01rust/actions/workflows/build.yml)
[![GitHub Stars](https://img.shields.io/github/stars/maybenotcat/ekd01rust?logo=github)](https://github.com/maybenotcat/ekd01rust/stargazers)

Experimental firmware for EKD01 displays, written in Rust without the MediaTek SDK. Two hardware builds: CAN and UART. The UART build supports Tongsheng UART and Bafang UART, selected in display settings (takes effect after restart).

The firmware has not been fully tested. Some features may not work as expected.

Uses Embassy, Slint, Trouble and littlefs_rust. The auxiliary MCU firmware is left unchanged.

Tested on a display that originally ran `EKD01_CAN_BF_N22`. This may matter for compatibility: the auxiliary MCU firmware is not updated, and devices running other firmware versions have not been tested.

<p>
  <img src="images/ekd01rust-theme-0-speed-25_3.png" alt="Main screen layout 1" width="32%">
  <img src="images/ekd01rust-theme-1-speed-25_3.png" alt="Main screen layout 2" width="32%">
  <img src="images/ekd01rust-menu-en.png" alt="Display settings menu in English" width="32%">
</p>

## Build

Install Rust through rustup. On Windows, install MSVC Build Tools and the Windows SDK.

```sh
cargo xtask build
cargo xtask build --variant uart
```

The default build is CAN. Kits are generated in `target/flash-kit-can` and `target/flash-kit-uart`. Both include the same single MT2502 Embassy Boot loader. CAN uses auxiliary-MCU button events; UART uses GPIO buttons. Install the build matching the physical display, not just the motor protocol.

## Flash

On Windows, install `drivers/windows/InstallDriver.exe`.

Run the flasher without arguments to use the GUI.

For the first installation, flash both the application and the included Embassy Boot loader:

```sh
cargo flasher download --kit target/flash-kit-can --bootloaders
```

Start the command, then connect the display via USB with main power disconnected. The flasher selects the first newly appearing serial port.

For subsequent application updates, keep the installed loader:

```sh
cargo flasher download --kit target/flash-kit-can
```

A bad firmware image can be recovered through the chip's built-in BootROM, even if the flash bootloaders are erased. Firmware flashing does not overwrite BootROM.

For a UART display, use `target/flash-kit-uart` instead. UART motor settings are local values; sending them does not imply controller readback verification. CAN advanced settings remain available in the CAN build.

To compile only the application without the host tools:

```sh
cargo build --release --locked --no-default-features --features board-can
# Or: --features board-uart
```

## BLE client

[Android app](https://github.com/maybenotcat/ekd01rust-android): telemetry, settings and firmware updates over BLE.

We enabled LESC in Trouble and used a controller ROM dump to make it report Bluetooth 4.2, allowing Android to use secure pairing. Enter the code shown on the display.

The read-only [Rust desktop example](ble-client/) uses the retained telemetry protocol. It has no pairing UI; pairing must be handled by the OS. It has not been retested with authenticated BLE.

```sh
cargo build-ble-client
cargo ble-client
```

On Linux, the example uses BlueZ; building also requires `pkg-config` and `libdbus-1-dev`.

## EKD01 CAN PCB

![Display PCB photo 1](images/pcb1.jpg)

![Display PCB photo 2](images/pcb2.jpg)
