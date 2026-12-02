//! Temporary capture runs after original patch upload, before Trouble owns BTIF.
use super::*;
use crate::bluetooth::rom_dump::{self, Crc32, Line};
use core::fmt::Write;

impl BluetoothController {
    pub async fn dump_boot_rom(flash: FlashBus) {
        let _active = rom_dump::ActiveGuard::new();
        DebugUart::log("[BTROM] START; diagnostic RAM reader; BT stack waits\n");
        let mut controller = match Self::start_with_patch(flash, ControllerPatch::RomReader).await {
            Ok(controller) => controller,
            Err(error) => {
                let _ = writeln!(DebugUart, "[BTROM] ABORT_INIT: {error:?}");
                return;
            }
        };
        let result = controller.capture_rom().await;
        // Also close after timeout/malformed responses; ordinary startup reopens
        // and resets the controller rather than inheriting a partial HCI exchange.
        controller.transport.close().await;
        if let Err(error) = result {
            let _ = writeln!(DebugUart, "[BTROM] ABORT: {error:?}; incomplete capture");
        }
        DebugUart::log("[BTROM] FINISHED; normal Bluetooth startup resumes\n");
    }

    async fn read_rom_word(&mut self, address: u32) -> Result<[u8; 4], ControllerError> {
        let mut reply = [0; 249];
        let length = self
            .command(0xfcd1, &address.to_le_bytes(), &mut reply)
            .await?;
        if length != 4 {
            DebugUart::hex("[BTROM] READ_RESPONSE_BYTES", length as u32);
            return Err(ControllerError::Response);
        }
        Ok(reply[..4].try_into().unwrap())
    }

    async fn capture_rom(&mut self) -> Result<(), ControllerError> {
        let hardware = self.read_rom_word(0x0300_0000).await?;
        let hardware = u16::from_le_bytes([hardware[0], hardware[1]]);
        DebugUart::hex("[BTROM] HW_ID", hardware as u32);
        if hardware != 0x8a00 {
            return Err(ControllerError::Hardware(hardware));
        }
        let rom_version = self.read_rom_word(0x0300_0004).await?;
        DebugUart::hex("[BTROM] ROM_REVISION", u32::from_le_bytes(rom_version));
        let vector = self.read_rom_word(0x40).await?;
        let marker = u32::from_le_bytes(
            self.read_rom_word(crate::bluetooth::rom_reader_patch::MARKER_ADDRESS)
                .await?,
        );
        DebugUart::hex("[BTROM] RAM_READER_MARKER", marker);
        if vector != [0x3a, 0x0f, 0xa8, 0x3c]
            || marker != crate::bluetooth::rom_reader_patch::MARKER
        {
            DebugUart::log("[BTROM] RAM_READER_SELF_TEST_FAILED; no bulk dump\n");
            return Err(ControllerError::Response);
        }
        DebugUart::log("[BTROM] RAM_READER_ACTIVE; direct controller CPU load\n");
        // The pre-patch capture returned zero throughout executable ROM despite
        // valid CRCs. These ROM routines are called by the original RAM patch.
        // Refuse to label a similarly masked read as a complete ROM dump.
        let mut probes = [[0; 4]; rom_dump::CODE_PROBES.len()];
        for (index, address) in rom_dump::CODE_PROBES.into_iter().enumerate() {
            probes[index] = self.read_rom_word(address).await?;
            let _ = writeln!(
                DebugUart,
                "[BTROM] CODE_PROBE {address:08X}: {:02X} {:02X} {:02X} {:02X}",
                probes[index][0], probes[index][1], probes[index][2], probes[index][3]
            );
        }
        if !rom_dump::code_probes_readable(&probes) {
            DebugUart::log(
                "[BTROM] CODE_UNREADABLE; no bulk dump; FCD1 did not expose ROM instructions\n",
            );
            return Err(ControllerError::Response);
        }
        let _ = writeln!(
            DebugUart,
            "[BTROM] BEGIN START={:08X} END={:08X} BYTES={} LINE_BYTES={}",
            rom_dump::START,
            rom_dump::END,
            rom_dump::END - rom_dump::START,
            rom_dump::LINE_BYTES
        );
        let started = crate::soc::time::Timer::now();
        let mut crc = Crc32::new();
        let mut line = [0; rom_dump::LINE_BYTES];
        let mut address = rom_dump::START;
        while address < rom_dump::END {
            for (index, word) in line.chunks_exact_mut(4).enumerate() {
                let current = address + index as u32 * 4;
                if crate::soc::time::Timer::now().wrapping_sub(started)
                    >= rom_dump::DEADLINE_SECONDS * 128
                {
                    DebugUart::hex("[BTROM] ERROR_ADDRESS", current);
                    return Err(ControllerError::Deadline);
                }
                match self.read_rom_word(current).await {
                    Ok(bytes) => word.copy_from_slice(&bytes),
                    Err(error) => {
                        DebugUart::hex("[BTROM] ERROR_ADDRESS", current);
                        return Err(error);
                    }
                }
            }
            crc.update(&line);
            let _ = writeln!(
                DebugUart,
                "{}",
                Line {
                    address,
                    bytes: &line
                }
            );
            address += rom_dump::LINE_BYTES as u32;
            if address % 256 == 0 {
                embassy_time::Timer::after_ticks(1).await;
            }
        }
        let _ = writeln!(
            DebugUart,
            "[BTROM] END BYTES={} CRC32={:08X}",
            address - rom_dump::START,
            crc.value()
        );
        Ok(())
    }
}
