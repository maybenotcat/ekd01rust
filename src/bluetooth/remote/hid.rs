//! Semantic controls emitted by validated HID input reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssistStep {
    Up,
    Down,
}
