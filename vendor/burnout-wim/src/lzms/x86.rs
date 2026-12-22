//! The LZMS x86 machine-code filter (port of wimlib's `lzms_x86_filter()`).
//!
//! The compressor runs this with `undo = false` before compressing, turning
//! relative addresses in likely-x86 instructions into absolute ones; the
//! decompressor runs it with `undo = true` afterwards. It always runs; there is
//! no flag in the compressed data.
//!
//! wimlib writes a sentinel byte near the end of the buffer to avoid a bounds
//! check in the scan loop; here the scan loop is simply bounded, which gives
//! identical results (no translation can start in the last 16 bytes, and a
//! translation starting just before that never reaches the sentinel position).

const X86_ID_WINDOW_SIZE: i32 = 65535;
const X86_MAX_TRANSLATION_OFFSET: i32 = 1023;

enum Opcode {
    Skip(usize),
    Relative(usize),
}

/// Classify potential opcodes. The REX cases intentionally test only the
/// R/M field, just as wimlib does.
fn opcode(data: &[u8]) -> Opcode {
    match (data[0], data[1], data[2]) {
        (0xE8, _, _) => Opcode::Relative(1),
        (0xFF, 0x15, _) => Opcode::Relative(2),
        (0xF0, 0x83, 0x05) => Opcode::Relative(3),
        (0x48 | 0x4C, 0x8D, b) if b & 7 == 5 => Opcode::Relative(3),
        (0x48, 0x8B, b) if b & 0xF7 == 5 => Opcode::Relative(3),
        // Relative jumps are skipped without translation.
        (0xE9, _, _) => Opcode::Skip(5),
        _ => Opcode::Skip(1),
    }
}

/// Run the filter over `data`. `last_target_usages` is scratch space (65536
/// entries) and is fully reinitialised here.
pub fn x86_filter(data: &mut [u8], last_target_usages: &mut [i32; 65536], undo: bool) {
    if data.len() <= 17 {
        return;
    }
    last_target_usages.fill(-X86_ID_WINDOW_SIZE - 1);
    let mut filter = Filter {
        last_target_usages,
        last_x86_pos: -X86_MAX_TRANSLATION_OFFSET - 1,
        undo,
    };
    // The first byte and the final 16 bytes cannot begin a translation.
    let tail = data.len() - 16;
    let mut p = 1usize;
    while p < tail {
        p = match opcode(&data[p..]) {
            Opcode::Skip(n) => p + n,
            Opcode::Relative(len) => filter.translate(data, p, len),
        };
    }
}

/// Tracks evidence of machine code across instructions: nearby references
/// to the same absolute address enable translation of subsequent operands.
struct Filter<'a> {
    last_target_usages: &'a mut [i32; 65536],
    last_x86_pos: i32,
    undo: bool,
}

impl Filter<'_> {
    fn translate(&mut self, data: &mut [u8], p: usize, opcode_len: usize) -> usize {
        // E8 is common in arbitrary data, so require stronger evidence.
        let max_offset = X86_MAX_TRANSLATION_OFFSET >> u32::from(opcode_len == 1);
        let start = p as i32;
        let end = p + opcode_len + 4;
        let operand = &mut data[p + opcode_len..end];
        let value = u32::from_le_bytes(operand.try_into().unwrap());
        let nearby = start - self.last_x86_pos <= max_offset;
        let relative = if nearby && self.undo {
            value.wrapping_sub(start as u32)
        } else {
            value
        };
        let absolute = relative.wrapping_add(start as u32);
        if nearby {
            let translated = if self.undo { relative } else { absolute };
            operand.copy_from_slice(&translated.to_le_bytes());
        }
        let last = &mut self.last_target_usages[absolute as u16 as usize];
        let last_byte = end as i32 - 1;
        if last_byte - *last <= X86_ID_WINDOW_SIZE {
            self.last_x86_pos = last_byte;
        }
        *last = last_byte;
        end
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_wimlib_relative_instruction_patterns_are_translated() {
        let patterns: &[(&[u8], bool)] = &[
            (&[0xE8], true),
            (&[0xE9], false),
            (&[0xFF, 0x15], true),
            (&[0xFF, 0x16], false),
            (&[0xF0, 0x83, 0x05], true),
            (&[0xF0, 0x83, 0x06], false),
            (&[0x48, 0x8D, 0x05], true),
            (&[0x4C, 0x8D, 0xFD], true),
            (&[0x48, 0x8B, 0x0D], true),
            (&[0x48, 0x8B, 0x15], false),
            (&[0x4C, 0x8B, 0x05], false),
        ];
        let mut scratch = Box::new([0; 65536]);
        for &(opcode, translated) in patterns {
            let mut input = vec![0x90];
            let target = 0x1234u32;
            let mut operand = 0;
            for _ in 0..3 {
                let relative = target - input.len() as u32;
                input.extend_from_slice(opcode);
                operand = input.len();
                input.extend_from_slice(&relative.to_le_bytes());
                input.push(0x90);
            }
            input.extend_from_slice(&[0; 16]);
            let mut expected = input.clone();
            if translated {
                expected[operand..operand + 4].copy_from_slice(&target.to_le_bytes());
            }
            let mut output = input.clone();
            x86_filter(&mut output, &mut scratch, false);
            assert_eq!(output, expected, "{opcode:02x?}");
            x86_filter(&mut output, &mut scratch, true);
            assert_eq!(output, input);
        }
    }

    #[test]
    fn filter_roundtrips_on_x86_like_data() {
        // Many E8 calls to the same targets so the detector kicks in.
        let mut data = Vec::new();
        for k in 0..4000u32 {
            data.extend_from_slice(&[0x90, 0xE8]);
            data.extend_from_slice(&(0x1000u32.wrapping_sub(k * 6)).to_le_bytes());
            if k % 7 == 0 {
                data.extend_from_slice(&[0x48, 0x8D, 0x05, 0x10, 0x20, 0x00, 0x00]);
            }
        }
        let orig = data.clone();
        let mut ltu = Box::new([0i32; 65536]);
        x86_filter(&mut data, &mut ltu, false);
        assert_ne!(data, orig, "filter should have translated something");
        x86_filter(&mut data, &mut ltu, true);
        assert_eq!(data, orig);
    }
}
