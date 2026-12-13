use super::patch::PAYLOAD as PATCH;
use super::{identity::Identity, transport::HciTransport};
mod rom_dump;
use crate::{
    soc::{
        DebugUart,
        btif::{Btif, BtifError},
    },
    storage::FlashBus,
};
const CONFIG_BYTES: [u8; 47] = [
    0, 0x66, 0, 0, 0, 0, 0xff, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0x10, 0,
    0x60, 0, 0x23, 7, 0x80, 0, 6, 7, 7, 3, 0x40, 0x1f, 0x40, 0x1f, 0, 4, 0x80, 0, 0,
];
const OPCODES: [u16; 11] = [
    0xfc1a, 0xfc7f, 0xfc1b, 0xfc75, 0xfc76, 0x0c0a, 0x0c26, 0xfc72, 0xfc79, 0xfc7a, 0xfc7d,
];
const LENGTHS: [usize; 11] = [6, 1, 1, 16, 3, 1, 2, 1, 6, 7, 2];

#[derive(Clone, Copy)]
enum ControllerPatch {
    Original,
    RomReader,
}
impl ControllerPatch {
    fn len(self) -> usize {
        match self {
            Self::Original => PATCH.len(),
            Self::RomReader => super::rom_reader_patch::TOTAL_BYTES,
        }
    }
    fn copy_range(self, offset: usize, output: &mut [u8]) {
        match self {
            Self::Original => output.copy_from_slice(&PATCH[offset..offset + output.len()]),
            Self::RomReader => super::rom_reader_patch::copy_range(offset, output),
        }
    }
}

#[derive(Debug)]
pub enum ControllerError {
    Transport(BtifError),
    Status(u16, u8),
    Deadline,
    Hardware(u16),
    Response,
    Identity,
    Security(super::security_policy::SecurityPrerequisiteError),
    RadioVersion,
}
impl From<BtifError> for ControllerError {
    fn from(error: BtifError) -> Self {
        Self::Transport(error)
    }
}
pub struct BluetoothController {
    pub transport: HciTransport,
    pub address: [u8; 6],
}
impl BluetoothController {
    pub async fn start(flash: FlashBus) -> Result<Self, ControllerError> {
        Self::start_with_patch(flash, ControllerPatch::Original).await
    }
    async fn start_with_patch(
        flash: FlashBus,
        patch: ControllerPatch,
    ) -> Result<Self, ControllerError> {
        DebugUart::log("[BT] CONTROLLER_INIT_ENTER\n");
        super::diagnostics::stage("BTIF");
        let io = Btif::open().await?;
        let mut controller = Self {
            transport: HciTransport::new(io),
            address: [0; 6],
        };
        if let Err(error) = controller.configure(flash, patch).await {
            controller.transport.close().await;
            return Err(error);
        }
        Ok(controller)
    }
    async fn exact(&self, out: &mut [u8]) -> Result<(), ControllerError> {
        let mut used = 0;
        while used < out.len() {
            let size = self.transport.io().read(&mut out[used..]).await?;
            if size == 0 {
                return Err(ControllerError::Response);
            }
            used += size;
        }
        Ok(())
    }
    async fn command(
        &mut self,
        opcode: u16,
        payload: &[u8],
        reply: &mut [u8],
    ) -> Result<usize, ControllerError> {
        if payload.len() > 255 {
            return Err(ControllerError::Response);
        }
        super::diagnostics::command(opcode);
        // ROM capture performs thousands of reads; data lines already identify them.
        if !matches!(opcode, 0xfcc4 | 0xfcd1) {
            DebugUart::hex("[BT] TX_OPCODE", opcode as u32);
        }
        self.transport
            .io()
            .send(&[1, opcode as u8, (opcode >> 8) as u8, payload.len() as u8])
            .await?;
        self.transport.io().send(payload).await?;
        embassy_time::with_timeout(embassy_time::Duration::from_secs(3), async {
            loop {
                let mut header = [0; 3];
                self.exact(&mut header).await?;
                if header[0] != 4 {
                    return Err(ControllerError::Response);
                }
                let mut body = [0; 255];
                let size = header[2] as usize;
                self.exact(&mut body[..size]).await?;
                if header[1] != 0x0e || size < 4 || u16::from_le_bytes([body[1], body[2]]) != opcode
                {
                    continue;
                }
                super::diagnostics::completion(opcode, body[3]);
                if body[3] != 0 {
                    return Err(ControllerError::Status(opcode, body[3]));
                }
                let count = size - 4;
                if count > reply.len() {
                    return Err(ControllerError::Response);
                }
                reply[..count].copy_from_slice(&body[4..size]);
                return Ok(count);
            }
        })
        .await
        .map_err(|_| ControllerError::Deadline)?
    }
    async fn configure(
        &mut self,
        flash: FlashBus,
        patch: ControllerPatch,
    ) -> Result<(), ControllerError> {
        let mut reply = [0; 249];
        use super::diagnostics::{self, Patch};
        diagnostics::stage("HCI reset");
        self.command(0x0c03, &[], &mut reply).await?;
        diagnostics::stage("Controller ID");
        if self.command(0x1001, &[], &mut reply).await? == 8 {
            diagnostics::update(|d| d.native = reply[..8].try_into().ok());
        }
        self.command(0x0c14, &[], &mut reply).await?;
        if self.command(0xfcd1, &[0, 0, 0, 3], &mut reply).await? < 2 {
            return Err(ControllerError::Response);
        }
        let hardware = u16::from_le_bytes([reply[0], reply[1]]);
        diagnostics::update(|d| d.hardware = Some(hardware));
        DebugUart::hex("[BT] HW_ID", hardware as u32);
        if hardware != super::radio_version::KNOWN_HW {
            diagnostics::warn_revision();
            DebugUart::log("[BT] WARNING: untested HW ID\n");
            diagnostics::fail("Unsupported HW");
            return Err(ControllerError::Hardware(hardware));
        }
        if self.command(0xfcd1, &[4, 0, 0, 3], &mut reply).await? < 1 {
            return Err(ControllerError::Response);
        }
        diagnostics::update(|d| d.rom = Some(reply[0]));
        DebugUart::hex("[BT] ROM_VERSION", reply[0] as u32);
        if reply[0] != super::radio_version::KNOWN_ROM {
            diagnostics::warn_revision();
            DebugUart::log("[BT] WARNING: untested ROM revision\n");
            if matches!(patch, ControllerPatch::RomReader) {
                return Err(ControllerError::Response);
            }
        }
        diagnostics::stage("Patch");
        if reply[0] == super::radio_version::KNOWN_ROM {
            diagnostics::update(|d| {
                d.patch = Patch::Transfer {
                    acknowledged: 0,
                    total: patch.len(),
                };
            });
            let mut offset = 0;
            while offset < patch.len() {
                let length = (patch.len() - offset).min(240);
                let mut packet = [0; 245];
                packet[0] = if offset + length == patch.len() {
                    2
                } else if offset == 0 {
                    0
                } else {
                    1
                };
                packet[1] = length as u8;
                patch.copy_range(offset, &mut packet[5..5 + length]);
                self.command(0xfcc4, &packet[..5 + length], &mut reply)
                    .await?;
                offset += length;
                diagnostics::update(|d| {
                    d.patch = Patch::Transfer {
                        acknowledged: offset,
                        total: patch.len(),
                    };
                });
                if offset == length || offset == patch.len() {
                    DebugUart::hex("[BT] PATCH_BYTES_SENT", offset as u32);
                }
            }
        }
        diagnostics::stage("Configuration");
        self.command(0x0c03, &[], &mut reply).await?;
        if self.command(0x2018, &[], &mut reply).await? < 8
            || reply[..6].iter().all(|b| *b == 0)
            || reply[..6].iter().all(|b| *b == 255)
        {
            return Err(ControllerError::Response);
        }
        diagnostics::stage("Identity");
        self.address =
            Identity::load_or_create(&mut flash.borrow_mut(), reply[..6].try_into().unwrap())
                .map_err(|_| ControllerError::Identity)?;
        diagnostics::stage("Configuration");
        let mut offset = 0;
        for (index, (&opcode, &length)) in OPCODES.iter().zip(LENGTHS.iter()).enumerate() {
            let mut data = [0u8; 16];
            data[..length].copy_from_slice(&CONFIG_BYTES[offset..offset + length]);
            offset += length;
            if index == 0 {
                data[..6].copy_from_slice(&self.address);
            }
            if index == 9 {
                data[0] = 0;
                data[3] = 0;
                data[4] = 0;
            }
            self.command(opcode, &data[..length], &mut reply).await?;
        }
        self.command(
            0xfc1e,
            &[0xbf, 0x3e, 0x8d, 0xfe, 0x9b, 0xff, 0x59, 0x87],
            &mut reply,
        )
        .await?;
        self.command(
            0xfc7c,
            &[1, 0xfa, 0x0a, 2, 0, 0xa6, 0x0e, 0, 0x40, 0],
            &mut reply,
        )
        .await?;
        self.command(0xfcd2, &[0], &mut reply).await?;
        self.command(0x0c03, &[], &mut reply).await?;
        if self.command(0x1005, &[], &mut reply).await? < 7 {
            return Err(ControllerError::Response);
        }
        self.transport.set_shared_buffers(
            u16::from_le_bytes([reply[0], reply[1]]),
            u16::from_le_bytes([reply[3], reply[4]]),
        );
        diagnostics::stage("LE security");
        self.check_security_prerequisites().await?;
        if matches!(patch, ControllerPatch::Original) {
            self.transport
                .enable_radio_version_override()
                .await
                .map_err(|_| ControllerError::RadioVersion)?;
        }
        DebugUart::log("[BT] CONTROLLER_CONFIG_COMPLETE; sleep disabled\n");
        Ok(())
    }

    async fn check_security_prerequisites(&mut self) -> Result<(), ControllerError> {
        use super::security_policy::{check_controller, check_random_sample};
        let mut commands = [0; 64];
        let mut features = [0; 8];
        if self.command(0x1002, &[], &mut commands).await? != commands.len()
            || self.command(0x2003, &[], &mut features).await? != features.len()
        {
            return Err(ControllerError::Response);
        }
        check_controller(&commands, &features).map_err(ControllerError::Security)?;
        DebugUart::hex(
            "[BT] DECLARED_SECURITY_COMMANDS_27_28",
            u16::from_le_bytes([commands[27], commands[28]]) as u32,
        );
        let mut previous = None;
        for _ in 0..4 {
            let mut sample = [0; 8];
            let length = self.command(0x2018, &[], &mut sample).await?;
            check_random_sample(previous.as_ref(), &sample[..length])
                .map_err(ControllerError::Security)?;
            previous = Some(sample);
        }
        DebugUart::log("[BT] LESC_HCI_PREREQUISITES_OK; software P256; no legacy\n");
        Ok(())
    }
}
