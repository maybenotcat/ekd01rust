#![no_std]
#![no_main]

extern crate alloc;

mod application;
mod battery;
mod bluetooth;
mod board;
mod boot;
mod crc;
mod hardware;
mod input;
mod localization;
mod motor;
mod odometer;
mod preferences;
mod protocol;
mod remote;
mod scheduler;
mod soc;
mod storage;
mod telemetry;
mod ui;
mod update;

use core::panic::PanicInfo;

#[global_allocator]
static HEAP: embedded_alloc::LlffHeap = embedded_alloc::LlffHeap::empty();
include!(concat!(env!("OUT_DIR"), "/build_id.rs"));

/// Bind OTA metadata to the image itself, independently of its filename.
#[used]
#[unsafe(link_section = ".image_descriptor")]
static IMAGE_DESCRIPTOR: [u8; 16] = {
    let mut bytes = *b"EKAP\x01\x00\x01\x00\0\0\0\0\0\0\0\0";
    bytes[5] = if cfg!(feature = "board-uart") { 1 } else { 0 };
    let hex = BUILD_ID.as_bytes();
    let mut i = 0;
    while i < 8 {
        let high = hex[i * 2];
        let low = hex[i * 2 + 1];
        let high = if high <= b'9' {
            high - b'0'
        } else {
            high - b'a' + 10
        };
        let low = if low <= b'9' {
            low - b'0'
        } else {
            low - b'a' + 10
        };
        bytes[8 + i] = high * 16 + low;
        i += 1;
    }
    bytes
};

core::arch::global_asm!(include_str!("../platform/entry.S"), options(raw));

#[unsafe(no_mangle)]
pub extern "C" fn firmware_main(magic: u32, inverse: u32, version: u32, trial: u32) -> ! {
    boot::capture_handoff(magic, inverse, version, trial);
    soc::DebugUart::log("[RUST] ENTRY; UART1 115200 inherited\n");
    soc::DebugUart::log("[RUST] HARDWARE=");
    soc::DebugUart::log(hardware::HARDWARE.name());
    soc::DebugUart::log("\n");
    soc::DebugUart::log("[RUST] BUILD_ID=");
    soc::DebugUart::log(BUILD_ID);
    soc::DebugUart::log("\n");
    soc::Watchdog::feed();
    if !soc::memory::Memory::probe_heap() {
        panic!("PSRAM heap probe failed");
    }
    let (start, size) = soc::memory::Memory::heap_range();
    unsafe {
        HEAP.init(start, size);
    }
    soc::memory::Memory::initialize_cache();
    soc::time::Timer::initialize_interrupts();
    scheduler::initialize(|_| {});
    soc::time::Timer::enable_irq();
    static EXECUTOR: static_cell::StaticCell<embassy_executor::raw::Executor> =
        static_cell::StaticCell::new();
    let executor = EXECUTOR.init(embassy_executor::raw::Executor::new(core::ptr::null_mut()));
    let spawner = executor.spawner();
    spawner.spawn(watchdog_task().unwrap());
    spawner.spawn(application_task(spawner).unwrap());
    loop {
        soc::DebugUart::flush_deferred();
        // This is the sole poll site, in thread mode. IRQs only enqueue work;
        // no task or interrupt may recursively poll this executor.
        unsafe { executor.poll() };
    }
}

#[embassy_executor::task]
async fn watchdog_task() {
    loop {
        soc::Watchdog::feed();
        embassy_time::Timer::after_ticks(16).await;
    }
}

#[embassy_executor::task]
async fn application_task(spawner: embassy_executor::Spawner) {
    application::Application::initialize(spawner)
        .await
        .run()
        .await;
}

#[unsafe(no_mangle)]
pub extern "C" fn fault_report(kind: u32, lr: u32, status: u32) -> ! {
    use core::fmt::Write;
    let _ = writeln!(
        soc::FaultUart,
        "[FAULT] KIND={kind:08X}\n[FAULT] LR={lr:08X}\n[FAULT] SPSR={status:08X}"
    );
    loop {
        core::hint::spin_loop();
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn irq_dispatch() {
    use soc::registers::*;
    let Some(line) = mt2502_hal::interrupt::pending() else {
        return;
    };
    match line {
        EKD_IRQ_GPT_LINE => soc::time::Timer::acknowledge(),
        EKD_IRQ_UART3_LINE => soc::bridge_uart::BridgeUart::irq(),
        EKD_IRQ_BTIF_LINE => soc::btif::Btif::irq(),
        other => fault_report(0x100 | other, 0, 0),
    }
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    use core::fmt::Write;
    let _ = writeln!(soc::FaultUart, "[PANIC] {info}");
    loop {
        core::hint::spin_loop();
    }
}
