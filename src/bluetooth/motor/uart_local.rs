//! Local configuration for original UART displays; neither motor provides write readback.
use crate::{
    motor::{bafang_can::transfer::RequestResult, client::MotorClient, mode::MotorProtocol},
    preferences::Settings,
};
use ekd01_app_protocol::Status;

pub struct UartSettings {
    protocol: MotorProtocol,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UartValues {
    pub wheel_x10: u16,
    pub speed_limit: u8,
}
impl UartSettings {
    pub fn new(protocol: MotorProtocol) -> Result<Self, Status> {
        if matches!(
            protocol,
            MotorProtocol::TongshengUart | MotorProtocol::BafangUart
        ) {
            Ok(Self { protocol })
        } else {
            Err(Status::Unsupported)
        }
    }
    fn request(&self, request: &[u8]) -> Result<(), Status> {
        if request.len() < 2 || request[0] != self.protocol as u8 || request[1] != 0 {
            Err(Status::Invalid)
        } else {
            Ok(())
        }
    }
    pub fn read(&self, motor: &mut MotorClient, request: &[u8], now: u32) -> Result<(), Status> {
        self.request(request)?;
        if request.len() != 3 || request[2] > 1 {
            return Err(Status::Invalid);
        }
        if request[2] == 1 {
            if motor.busy() {
                return Err(Status::Busy);
            }
            accepted(motor.read_basic(now))?;
        }
        Ok(())
    }
    pub fn values(&self, request: &[u8], revision: u32) -> Result<UartValues, Status> {
        self.request(request)?;
        if request.len() != 10 {
            return Err(Status::Invalid);
        }
        if u32::from_le_bytes(request[2..6].try_into().unwrap()) != revision {
            return Err(Status::Conflict);
        }
        let limit = u16::from_le_bytes(request[6..8].try_into().unwrap());
        let wheel = u16::from_le_bytes(request[8..10].try_into().unwrap());
        let valid = if self.protocol == MotorProtocol::TongshengUart {
            crate::motor::tongsheng::codec::valid_settings(limit, wheel)
        } else {
            (1000..=9900).contains(&limit) && limit % 100 == 0 && (50..=350).contains(&wheel)
        };
        if !valid {
            return Err(Status::Invalid);
        }
        Ok(UartValues {
            wheel_x10: wheel,
            speed_limit: (limit / 100) as u8,
        })
    }
    pub fn apply(
        &self,
        motor: &mut MotorClient,
        values: UartValues,
        now: u32,
    ) -> Result<(), Status> {
        if motor.busy() {
            return Err(Status::Busy);
        }
        accepted(motor.apply_basic(
            [
                values.speed_limit as u16 * 100,
                values.wheel_x10,
                crate::motor::uart_wheel_circumference(values.wheel_x10),
            ],
            now,
        ))
    }
    pub fn snapshot(
        &self,
        motor: &MotorClient,
        settings: &Settings,
        revision: u32,
        persisted: bool,
    ) -> [u8; 16] {
        let mut bytes = [0; 16];
        bytes[0] = 1;
        bytes[1] = self.protocol as u8;
        // 11 means locally configured, without a controller acknowledgement.
        bytes[3] = if motor.busy() { 3 } else { 11 };
        bytes[4..8].copy_from_slice(&revision.to_le_bytes());
        bytes[8] = 1 | ((persisted as u8) << 1);
        bytes[9] = motor.status().levels;
        let (limit, wheel) = if self.protocol == MotorProtocol::TongshengUart {
            crate::motor::tongsheng::codec::normalize_settings(
                settings.uart_speed_limit,
                settings.uart_wheel_x10,
            )
        } else {
            (settings.uart_speed_limit, settings.uart_wheel_x10)
        };
        bytes[10..12].copy_from_slice(&(limit as u16 * 100).to_le_bytes());
        bytes[12..14].copy_from_slice(&wheel.to_le_bytes());
        bytes[14..16].copy_from_slice(&crate::motor::uart_wheel_circumference(wheel).to_le_bytes());
        bytes
    }
}
pub(super) fn accepted(result: RequestResult) -> Result<(), Status> {
    match result {
        RequestResult::Accepted => Ok(()),
        RequestResult::Busy => Err(Status::Busy),
        RequestResult::Offline => Err(Status::Offline),
        _ => Err(Status::Invalid),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tongsheng_ble_bounds_do_not_change_bafang_uart_bounds() {
        for (limit, wheel, tong_ok, bafang_ok) in [
            (1000u16, 50u16, false, true),
            (6000, 350, false, true),
            (9900, 340, true, true),
            (10000, 340, false, false),
            (1100, 60, true, true),
            (2500, 265, false, true),
        ] {
            for (protocol, expected) in [
                (MotorProtocol::TongshengUart, tong_ok),
                (MotorProtocol::BafangUart, bafang_ok),
            ] {
                let mut request = [0; 10];
                request[0] = protocol as u8;
                request[6..8].copy_from_slice(&limit.to_le_bytes());
                request[8..10].copy_from_slice(&wheel.to_le_bytes());
                assert_eq!(
                    UartSettings::new(protocol)
                        .unwrap()
                        .values(&request, 0)
                        .is_ok(),
                    expected
                );
            }
        }
    }
    #[test]
    fn original_uart_backends_have_local_bounds_and_cannot_accept_can_or_bbs_payloads() {
        let adapter = UartSettings::new(MotorProtocol::TongshengUart).unwrap();
        let mut request = [1, 0, 7, 0, 0, 0, 0xc4, 9, 4, 1];
        assert_eq!(
            adapter.values(&request, 7).unwrap(),
            UartValues {
                wheel_x10: 260,
                speed_limit: 25
            }
        );
        assert_eq!(adapter.values(&request, 8), Err(Status::Conflict));
        request[0] = 2;
        assert_eq!(adapter.values(&request, 7), Err(Status::Invalid));
        request[0] = 1;
        request[6] = 0xc5;
        assert_eq!(adapter.values(&request, 7), Err(Status::Invalid));
        assert!(UartSettings::new(MotorProtocol::BbsFw).is_err());
        assert!(UartSettings::new(MotorProtocol::BafangCan).is_err());
    }
}
