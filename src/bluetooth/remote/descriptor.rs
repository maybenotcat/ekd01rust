//! Bounded HID report-map interpretation. HOGP Report values omit Report ID.
use super::hid::AssistStep;

#[derive(Clone, Copy, Default)]
struct Global {
    page: u32,
    logical_min: i32,
    size: u32,
    count: u32,
    id: u8,
}
#[derive(Clone, Copy, Default)]
struct Field {
    offset: u16,
    size: u8,
    count: u8,
    page: u16,
    usage: u16,
    value: u32,
    array: bool,
}

pub struct ReportPlan {
    fields: [Field; 16],
    length: usize,
    bits: u16,
    down: Option<AssistStep>,
}
impl ReportPlan {
    pub fn controls(&self) -> u8 {
        self.fields[..self.length].iter().fold(0, |mask, field| {
            mask | match step(field.page, field.usage) {
                Some(AssistStep::Up) => 1,
                Some(AssistStep::Down) => 2,
                None => 0,
            }
        })
    }
    pub fn from_map(map: &[u8], report_id: u8) -> Option<Self> {
        let mut plan = Self {
            fields: [Field::default(); 16],
            length: 0,
            bits: 0,
            down: None,
        };
        let mut global = Global::default();
        let mut stack = [Global::default(); 4];
        let mut depth = 0;
        let mut usages = [0u32; 32];
        let mut usage_count = 0;
        let mut minimum = None;
        let mut maximum = None;
        let mut pos = 0;
        while pos < map.len() {
            let prefix = map[pos];
            pos += 1;
            if prefix == 0xfe {
                return None;
            }
            let size = match prefix & 3 {
                3 => 4,
                n => n as usize,
            };
            let bytes = map.get(pos..pos + size)?;
            pos += size;
            let value = bytes
                .iter()
                .enumerate()
                .fold(0u32, |v, (i, b)| v | (*b as u32) << (8 * i));
            match ((prefix >> 2) & 3, prefix >> 4) {
                (1, 0) => global.page = value,
                (1, 1) if size == 0 => global.logical_min = 0,
                (1, 1) if size != 0 => {
                    global.logical_min = ((value << (32 - size * 8)) as i32) >> (32 - size * 8)
                }
                (1, 7) => global.size = value,
                (1, 8) if value > 0 && value <= 255 => global.id = value as u8,
                (1, 8) => return None,
                (1, 9) => global.count = value,
                (1, 10) => {
                    *stack.get_mut(depth)? = global;
                    depth += 1;
                }
                (1, 11) => {
                    depth = depth.checked_sub(1)?;
                    global = stack[depth];
                }
                (2, 0) => {
                    *usages.get_mut(usage_count)? = value;
                    usage_count += 1;
                }
                (2, 1) => minimum = Some(value),
                (2, 2) => maximum = Some(value),
                (0, 8) if global.id == report_id => {
                    if global.size == 0
                        || global.size > 32
                        || global.count == 0
                        || global.count > 64
                    {
                        return None;
                    }
                    let bits = global.size.checked_mul(global.count)?;
                    if bits > 512 || plan.bits as u32 + bits > 512 {
                        return None;
                    }
                    if value & 1 == 0 {
                        if value & 2 == 0 {
                            for (page, usage) in [(7u16, 0x28u16), (0x0c, 0xe9), (0x0c, 0xea)] {
                                let index = usages[..usage_count]
                                    .iter()
                                    .position(|&local| {
                                        let local_page = if local > 0xffff {
                                            local >> 16
                                        } else {
                                            global.page
                                        };
                                        local_page == page as u32 && local as u16 == usage
                                    })
                                    .map(|i| i as u32)
                                    .or_else(|| {
                                        let min = minimum?;
                                        let max = maximum?;
                                        let local_page =
                                            if min > 0xffff { min >> 16 } else { global.page };
                                        (local_page == page as u32
                                            && (min as u16..=max as u16).contains(&usage))
                                        .then(|| usage as u32 - (min & 0xffff))
                                    });
                                if let Some(index) = index {
                                    let encoded =
                                        global.logical_min.checked_add(index.try_into().ok()?)?
                                            as u32;
                                    let mask = u32::MAX >> (32 - global.size);
                                    if global.logical_min >= 0 && encoded > mask {
                                        continue;
                                    }
                                    plan.push(Field {
                                        offset: plan.bits,
                                        size: global.size as u8,
                                        count: global.count as u8,
                                        page,
                                        usage,
                                        value: encoded & mask,
                                        array: true,
                                    })?;
                                }
                            }
                        } else {
                            for index in 0..global.count as usize {
                                let usage = if index < usage_count {
                                    usages[index]
                                } else if let Some(minimum) = minimum {
                                    minimum
                                        .checked_add(index as u32)?
                                        .min(maximum.unwrap_or(u32::MAX))
                                } else if usage_count != 0 {
                                    usages[usage_count - 1]
                                } else {
                                    return None;
                                };
                                let page = if usage > 0xffff {
                                    usage >> 16
                                } else {
                                    global.page
                                };
                                if step(page as u16, usage as u16).is_some() {
                                    plan.push(Field {
                                        offset: plan.bits + index as u16 * global.size as u16,
                                        size: global.size as u8,
                                        count: 1,
                                        page: page.try_into().ok()?,
                                        usage: usage as u16,
                                        value: 0,
                                        array: false,
                                    })?;
                                }
                            }
                        }
                    }
                    plan.bits += bits as u16;
                }
                _ => {}
            }
            if (prefix >> 2) & 3 == 0 {
                usage_count = 0;
                minimum = None;
                maximum = None;
            }
        }
        (depth == 0 && plan.length != 0 && plan.bits != 0).then_some(plan)
    }
    fn push(&mut self, field: Field) -> Option<()> {
        *self.fields.get_mut(self.length)? = field;
        self.length += 1;
        Some(())
    }
    pub fn byte_len(&self) -> usize {
        (self.bits as usize).div_ceil(8)
    }

    pub fn update_shutter(&mut self, report_id: u8, data: &[u8]) -> Option<AssistStep> {
        // This AB Shutter3 variant sends a fixed eight-byte bitmap on report 1,
        // although that report is declared as two bytes in its report map.
        if report_id == 1 && self.byte_len() == 2 && data.len() == 8 {
            return match data {
                [0x40, 0, 0, 0, 0, 0, 0, 0] => self.transition(Some(AssistStep::Up)),
                [0x80, 0, 0, 0, 0, 0, 0, 0] => self.transition(Some(AssistStep::Down)),
                [0, 0, 0, 0, 0, 0, 0, 0] => self.transition(None),
                _ => None,
            };
        }
        self.update(data)
    }

    pub fn update(&mut self, data: &[u8]) -> Option<AssistStep> {
        if data.len() != self.byte_len() {
            return None;
        }
        let mut next = None;
        for field in &self.fields[..self.length] {
            for index in 0..field.count as usize {
                let bit = field.offset as usize + index * field.size as usize;
                let value = (0..field.size as usize).fold(0u32, |v, i| {
                    v | (((data[(bit + i) / 8] >> ((bit + i) % 8)) & 1) as u32) << i
                });
                if field.array && field.page == 7 && (1..=3).contains(&value) {
                    return None; // Keyboard rollover is not a release or a new press.
                }
                if (field.array && value != field.value) || (!field.array && value == 0) {
                    continue;
                }
                if let Some(key) = step(field.page, field.usage) {
                    if next.is_some_and(|old| old != key) {
                        return None;
                    }
                    next = Some(key);
                }
            }
        }
        self.transition(next)
    }

    fn transition(&mut self, next: Option<AssistStep>) -> Option<AssistStep> {
        let event = (next != self.down).then_some(next).flatten();
        self.down = next;
        event
    }
}
fn step(page: u16, usage: u16) -> Option<AssistStep> {
    match (page, usage) {
        (7, 0x28) => Some(AssistStep::Down),
        (0x0c, 0xe9) => Some(AssistStep::Up),
        (0x0c, 0xea) => Some(AssistStep::Down),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shutter_bitmap_has_distinct_buttons_and_zero_is_release() {
        let map = [
            0x05, 0x0c, 0x85, 1, 0x75, 1, 0x95, 6, 0x81, 1, 0x09, 0xe9, 0x09, 0xea, 0x95, 2, 0x81,
            2, 0x75, 8, 0x95, 1, 0x81, 1,
        ];
        let mut plan = ReportPlan::from_map(&map, 1).unwrap();
        assert_eq!(plan.byte_len(), 2);
        assert_eq!(
            plan.update_shutter(1, &[0x40, 0, 0, 0, 0, 0, 0, 0]),
            Some(AssistStep::Up)
        );
        assert_eq!(plan.update_shutter(1, &[0x40, 0, 0, 0, 0, 0, 0, 0]), None);
        assert_eq!(plan.update_shutter(1, &[0; 8]), None);
        assert_eq!(
            plan.update_shutter(1, &[0x40, 0, 0, 0, 0, 0, 0, 0]),
            Some(AssistStep::Up)
        );
        assert_eq!(plan.update_shutter(1, &[0; 8]), None);
        assert_eq!(plan.update_shutter(1, &[0x80, 0, 0, 0, 0, 0, 0, 1]), None);
        assert_eq!(
            plan.update_shutter(1, &[0x80, 0, 0, 0, 0, 0, 0, 0]),
            Some(AssistStep::Down)
        );
    }

    #[test]
    fn keyboard_modifiers_padding_report_ids_and_release_edges_are_respected() {
        let map = [
            0x05, 7, 0x85, 1, 0x19, 0xe0, 0x29, 0xe7, 0x75, 1, 0x95, 8, 0x81, 2, 0x75, 8, 0x95, 1,
            0x81, 1, 0x19, 0, 0x29, 0x65, 0x95, 6, 0x81, 0, 0x05, 0x0c, 0x85, 2, 0x75, 16, 0x95, 1,
            0x19, 0, 0x2a, 0xff, 0x03, 0x81, 0,
        ];
        let mut keyboard = ReportPlan::from_map(&map, 1).unwrap();
        let mut consumer = ReportPlan::from_map(&map, 2).unwrap();
        assert_eq!(keyboard.controls(), 2);
        assert_eq!(consumer.controls(), 3);
        let enter = [0, 0, 0x28, 0, 0, 0, 0, 0];
        assert_eq!(keyboard.update(&enter), Some(AssistStep::Down));
        assert_eq!(keyboard.update(&enter), None);
        assert_eq!(consumer.update(&[0xe9, 0]), Some(AssistStep::Up));
        assert_eq!(keyboard.update(&[0; 8]), None);
        assert_eq!(consumer.update(&[0xe9, 0]), None);
        assert_eq!(keyboard.update(&[0, 0, 1, 0, 0, 0, 0, 0]), None);
        assert_eq!(keyboard.update(&enter), Some(AssistStep::Down));
        assert_eq!(keyboard.update(&[0; 7]), None);
        assert_eq!(keyboard.update(&[0, 0, 4, 0, 0, 0, 0, 0]), None);
    }
    #[test]
    fn array_indices_follow_logical_minimum_and_usage_list() {
        let map = [
            0x05, 0x0c, 0x09, 0xe9, 0x09, 0xea, 0x15, 1, 0x25, 2, 0x75, 8, 0x95, 1, 0x81, 0,
        ];
        let mut plan = ReportPlan::from_map(&map, 0).unwrap();
        assert_eq!(plan.controls(), 3);
        assert_eq!(plan.update(&[0]), None);
        assert_eq!(plan.update(&[1]), Some(AssistStep::Up));
        assert_eq!(plan.update(&[1]), None);
        assert_eq!(plan.update(&[0]), None);
        assert_eq!(plan.update(&[2]), Some(AssistStep::Down));
    }
    #[test]
    fn malformed_and_oversized_descriptors_are_rejected_without_panicking() {
        for map in [
            &[0xfe][..],
            &[0x77, 1][..],
            &[0xb4][..],
            &[0x05, 7, 0x75, 33, 0x95, 1, 0x81, 0][..],
            &[0x05, 7, 0x75, 8, 0x96, 255, 255, 0x81, 0][..],
        ] {
            assert!(ReportPlan::from_map(map, 0).is_none());
        }
    }
    #[test]
    fn consumer_array_and_bitmap_use_descriptor_offsets_not_any_nonzero_byte() {
        let map = [
            0x05, 0x0c, 0x85, 2, 0x75, 16, 0x95, 1, 0x19, 0, 0x2a, 0xff, 0x03, 0x81, 0,
        ];
        let mut plan = ReportPlan::from_map(&map, 2).unwrap();
        assert_eq!(plan.update(&[0xe9, 0]), Some(AssistStep::Up));
        assert_eq!(plan.update(&[0xe9, 0]), None);
        assert_eq!(plan.update(&[0, 0]), None);
        assert!(ReportPlan::from_map(&map, 1).is_none());
        let map = [
            0x05, 0x0c, 0x09, 0xe9, 0x75, 1, 0x95, 1, 0x81, 2, 0x75, 7, 0x95, 1, 0x81, 1,
        ];
        let mut plan = ReportPlan::from_map(&map, 0).unwrap();
        assert_eq!(plan.update(&[0x80]), None);
        assert_eq!(plan.update(&[1]), Some(AssistStep::Up));
    }
}
