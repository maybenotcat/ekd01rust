//! Persisted motor transport selection; IDs are part of the settings format.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum MotorProtocol {
    #[default]
    BafangCan = 0,
    TongshengUart = 1,
    BafangUart = 2,
    BbsFw = 3,
}
impl MotorProtocol {
    pub const fn for_hardware(self) -> Self {
        match crate::hardware::HARDWARE {
            crate::hardware::Hardware::Can => Self::BafangCan,
            crate::hardware::Hardware::Uart => match self {
                Self::BafangUart => Self::BafangUart,
                Self::BbsFw => Self::BbsFw,
                _ => Self::TongshengUart,
            },
        }
    }
    pub const fn hardware_default() -> Self {
        Self::BafangCan.for_hardware()
    }
    pub fn from_id(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::BafangCan),
            1 => Some(Self::TongshengUart),
            2 => Some(Self::BafangUart),
            3 => Some(Self::BbsFw),
            _ => None,
        }
    }
    pub fn next(self) -> Self {
        match self {
            Self::BafangCan => Self::TongshengUart,
            Self::TongshengUart => Self::BafangUart,
            Self::BafangUart => Self::BbsFw,
            Self::BbsFw => Self::TongshengUart,
        }
    }
}
