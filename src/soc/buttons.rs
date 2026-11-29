use super::{DebugUart, pmu::Pmu};
use crate::hardware::HARDWARE;
use crate::input::{ButtonEvents, ButtonFilter};
use ekd01_board::keys::KeyMatrix;

pub struct Buttons {
    filter: ButtonFilter,
    matrix: Option<KeyMatrix>,
    last_columns: Option<u8>,
    scan_failed: bool,
    queue: [ButtonEvents; 16],
    head: usize,
    tail: usize,
    held: u8,
}
impl Buttons {
    pub fn initialize(now: u32) -> Self {
        let matrix = if HARDWARE.uses_mcu_keys() {
            DebugUart::log("[KEY] CAN; MCU UART events; PMU POWER\n");
            None
        } else {
            let [plus, minus] = HARDWARE.key_columns();
            DebugUart::log("[KEY] UART; GPIO21 row, GPIO16/15 columns; PMU POWER\n");
            Some(KeyMatrix::initialize(21, plus, minus))
        };
        Self {
            filter: ButtonFilter::new(now),
            matrix,
            last_columns: None,
            scan_failed: false,
            queue: [ButtonEvents::default(); 16],
            head: 0,
            tail: 0,
            held: 0,
        }
    }
    fn publish(&mut self, mut event: ButtonEvents) {
        self.held = event.held;
        if event.pressed | event.released | event.short | event.long | event.repeat == 0 {
            return;
        }
        let next = (self.head + 1) & 15;
        if next == self.tail {
            self.tail = self.head;
            event = ButtonEvents {
                held: self.held,
                ..ButtonEvents::default()
            };
        }
        self.queue[self.head] = event;
        self.head = next;
    }
    pub fn mcu(&mut self, code: u8, now: u32) {
        if HARDWARE.uses_mcu_keys() {
            if let Some(event) = self.filter.mcu_event(code, now) {
                DebugUart::hex("[KEY] MCU_EVENT", code as u32);
                self.publish(event);
            }
        }
    }
    pub fn service(&mut self, pmu: &Pmu, now: u32) {
        let (column_state, columns_valid) = match self.matrix.as_mut() {
            Some(matrix) => matrix.sample(now),
            None => (self.held & 3, true),
        };
        let physical = column_state | if pmu.power_pressed() { 4 } else { 0 };
        if self.matrix.is_some() && columns_valid && self.last_columns != Some(column_state) {
            self.last_columns = Some(column_state);
            DebugUart::hex("[KEY] MATRIX_RAW", column_state as u32);
        }
        if !columns_valid && !self.scan_failed {
            DebugUart::log("[KEY] MATRIX_SETTLE_FAILED\n");
            self.scan_failed = true;
        }
        let raw = physical;
        let valid = 4 | if columns_valid { 3 } else { 0 };
        let event = self.filter.sample(raw, valid, now);
        if event.pressed != 0 {
            DebugUart::hex("[KEY] DOWN", event.pressed as u32);
        }
        if event.released != 0 {
            DebugUart::hex("[KEY] UP", event.released as u32);
        }
        if event.long != 0 {
            DebugUart::hex("[KEY] LONG", event.long as u32);
        }
        self.publish(event);
    }
    pub fn take(&mut self, now: u32) -> ButtonEvents {
        if self.tail == self.head {
            return ButtonEvents {
                held: self.held,
                queued_tick: now,
                ..ButtonEvents::default()
            };
        }
        let event = self.queue[self.tail];
        self.tail = (self.tail + 1) & 15;
        event
    }
}
