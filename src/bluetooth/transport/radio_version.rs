//! Private initialization transactions, including after the host's HCI Reset.
use super::{HciTransport, TransportError};
use crate::bluetooth::diagnostics;
use crate::{bluetooth::radio_version as version, soc::DebugUart};

impl HciTransport {
    /// Called only before Trouble owns the transport. Subsequent resets are
    /// checked by `read`, before their completion is delivered to the host.
    pub async fn enable_radio_version_override(&mut self) -> Result<(), TransportError> {
        self.configure_radio_version().await?;
        self.radio_version_override = true;
        Ok(())
    }

    /// Caller holds exclusive initialization access, or both RX and TX locks.
    async fn version_command<const N: usize>(
        &self,
        opcode: u16,
        payload: &[u8],
    ) -> Result<[u8; N], TransportError> {
        diagnostics::command(opcode);
        embassy_time::with_timeout(embassy_time::Duration::from_secs(3), async {
            self.io
                .send(&[1, opcode as u8, (opcode >> 8) as u8, payload.len() as u8])
                .await?;
            self.io.send(payload).await?;
            let mut header = [0; 3];
            self.exact(&mut header).await?;
            if header != [4, 0x0e, (N + 4) as u8] {
                return Err(TransportError::packet());
            }
            let mut completion = [0; 4];
            self.exact(&mut completion).await?;
            diagnostics::completion(
                u16::from_le_bytes([completion[1], completion[2]]),
                completion[3],
            );
            if completion[0] == 0
                || u16::from_le_bytes([completion[1], completion[2]]) != opcode
                || completion[3] != 0
            {
                return Err(TransportError::packet());
            }
            let mut result = [0; N];
            self.exact(&mut result).await?;
            Ok(result)
        })
        .await
        .map_err(|_| TransportError::packet())?
    }

    pub(super) async fn configure_radio_version(&self) -> Result<(), TransportError> {
        let previous = diagnostics::snapshot().stage;
        diagnostics::stage("Radio version");
        let result = self.configure_radio_version_inner().await;
        if result.is_ok() {
            diagnostics::stage(previous);
        } else {
            diagnostics::fail("Radio version I/O");
            DebugUart::log("[BT] RADIO_VERSION_FAILED; refusing unverified override\n");
        }
        result
    }

    async fn configure_radio_version_inner(&self) -> Result<(), TransportError> {
        // These are reads of the controller's identification registers. Writes
        // below are restricted to one proven SRAM word, never ROM or MMIO.
        let hardware = self
            .version_command::<4>(version::READ_WORD, &0x0300_0000u32.to_le_bytes())
            .await?;
        diagnostics::update(|d| d.registers[0] = Some(u32::from_le_bytes(hardware)));
        let rom = self
            .version_command::<4>(version::READ_WORD, &0x0300_0004u32.to_le_bytes())
            .await?;
        diagnostics::update(|d| d.registers[1] = Some(u32::from_le_bytes(rom)));
        DebugUart::hex("[BT] RADIO_HW_REGISTER", u32::from_le_bytes(hardware));
        DebugUart::hex("[BT] RADIO_ROM_REGISTER", u32::from_le_bytes(rom));
        if !version::supported_rom(hardware, rom) {
            diagnostics::warn_revision();
            diagnostics::fail("Unsupported ROM");
            DebugUart::log("[BT] RADIO_VERSION_UNSUPPORTED_ROM\n");
            return Err(TransportError::packet());
        }
        let first = self
            .version_command::<4>(version::READ_WORD, &version::VERSION_BLOCK.to_le_bytes())
            .await?;
        diagnostics::update(|d| d.block[0] = Some(u32::from_le_bytes(first)));
        let current = self
            .version_command::<4>(version::READ_WORD, &version::VERSION_WORD.to_le_bytes())
            .await?;
        diagnostics::update(|d| d.block[1] = Some(u32::from_le_bytes(current)));
        let block = [
            first[0], first[1], first[2], first[3], current[0], current[1], current[2], current[3],
        ];
        let hci = self
            .version_command::<8>(version::READ_LOCAL_VERSION, &[])
            .await?;
        DebugUart::hex(
            "[BT] RADIO_VERSION_WORD_BEFORE",
            u32::from_le_bytes(current),
        );
        let replacement = version::replacement(block, hci).ok_or_else(|| {
            diagnostics::fail("Version layout");
            DebugUart::hex("[BT] RADIO_VERSION_BLOCK_FIRST", u32::from_le_bytes(first));
            DebugUart::hex(
                "[BT] RADIO_HCI_VERSION_FIRST",
                u32::from_le_bytes(hci[..4].try_into().unwrap()),
            );
            DebugUart::hex(
                "[BT] RADIO_HCI_VERSION_LAST",
                u32::from_le_bytes(hci[4..].try_into().unwrap()),
            );
            DebugUart::log("[BT] RADIO_VERSION_LAYOUT_MISMATCH\n");
            TransportError::packet()
        })?;
        if current != replacement {
            let mut payload = [0; 8];
            payload[..4].copy_from_slice(&version::VERSION_WORD.to_le_bytes());
            payload[4..].copy_from_slice(&replacement);
            self.version_command::<0>(version::WRITE_WORD, &payload)
                .await?;
        }
        let actual = self
            .version_command::<4>(version::READ_WORD, &version::VERSION_WORD.to_le_bytes())
            .await?;
        let verified_hci = self
            .version_command::<8>(version::READ_LOCAL_VERSION, &[])
            .await?;
        let mut expected_hci = hci;
        expected_hci[0] = version::BLUETOOTH_42;
        expected_hci[3] = version::BLUETOOTH_42;
        if actual != replacement || verified_hci != expected_hci {
            diagnostics::fail("Version verify");
            return Err(TransportError::packet());
        }
        DebugUart::log("[BT] RADIO_VERSION_4_2_VERIFIED; shared HCI/LL SRAM\n");
        Ok(())
    }
}
