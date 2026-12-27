//! Rewraps Windows PE and Mach-O executables as static ELF files.
//!
//! The Windows and Apple ABIs differ from the ELF ones in the *compilers*, not in anything the
//! operating system does. Since test programs are freestanding (no imports, raw Linux system calls,
//! fixed load address), their machine code runs unmodified under Linux or qemu-user once the
//! segments are mapped where the linker put them. That needs no Windows or macOS machine.

struct Segment {
    addr: u64,
    mem: u64,
    data: Vec<u8>,
}

struct Image {
    machine: u16,
    is64: bool,
    entry: u64,
    segs: Vec<Segment>,
}

fn u16_at(b: &[u8], o: usize) -> usize {
    u16::from_le_bytes(b[o..o + 2].try_into().unwrap()) as usize
}
fn u32_at(b: &[u8], o: usize) -> usize {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap()) as usize
}
fn u64_at(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}

const EM_386: u16 = 3;
const EM_X86_64: u16 = 62;
const EM_AARCH64: u16 = 183;

pub fn pe_to_elf(b: &[u8]) -> Result<Vec<u8>, String> {
    if b.len() < 0x40 || &b[..2] != b"MZ" {
        return Err("not a PE file".into());
    }
    let pe = u32_at(b, 0x3c);
    let (machine, is64) = match u16_at(b, pe + 4) {
        0x14c => (EM_386, false),
        0x8664 => (EM_X86_64, true),
        0xaa64 => (EM_AARCH64, true),
        m => return Err(format!("unknown PE machine {m:#x}")),
    };
    let nsec = u16_at(b, pe + 6);
    let opt = pe + 24;
    let entry = u32_at(b, opt + 16) as u64;
    let base = if is64 { u64_at(b, opt + 24) } else { u32_at(b, opt + 28) as u64 };
    let sections = opt + u16_at(b, pe + 20);
    let mut segs = vec![];
    for i in 0..nsec {
        let s = sections + i * 40;
        let (vsize, va) = (u32_at(b, s + 8), u32_at(b, s + 12));
        let (raw, ptr) = (u32_at(b, s + 16).min(vsize), u32_at(b, s + 20));
        segs.push(Segment {
            addr: base + va as u64,
            mem: vsize as u64,
            data: b[ptr..ptr + raw].to_vec(),
        });
    }
    Ok(write_elf(&Image { machine, is64, entry: base + entry, segs }))
}

pub fn macho_to_elf(b: &[u8]) -> Result<Vec<u8>, String> {
    let wide = match u32_at(b, 0) {
        0xfeed_facf => true,
        0xfeed_face => false,
        m => return Err(format!("not a Mach-O file ({m:#x})")),
    };
    let machine = match u32_at(b, 4) {
        0x0100_0007 => EM_X86_64,
        // arm64 and arm64_32. The latter is still AArch64 machine code, just with small pointers.
        0x0100_000c | 0x0200_000c => EM_AARCH64,
        m => return Err(format!("unknown Mach-O CPU type {m:#x}")),
    };
    let mut segs = vec![];
    let (mut text, mut entry_off) = (0, None);
    let mut off = if wide { 32 } else { 28 };
    for _ in 0..u32_at(b, 16) {
        let (cmd, size) = (u32_at(b, off), u32_at(b, off + 4));
        let seg = match cmd {
            0x19 => Some((
                u64_at(b, off + 24),
                u64_at(b, off + 32),
                u64_at(b, off + 40) as usize,
                u64_at(b, off + 48) as usize,
            )),
            0x1 => Some((
                u32_at(b, off + 24) as u64,
                u32_at(b, off + 28) as u64,
                u32_at(b, off + 32),
                u32_at(b, off + 36),
            )),
            0x8000_0028 => {
                entry_off = Some(u64_at(b, off + 8));
                None
            }
            _ => None,
        };
        if let Some((addr, mem, fo, fs)) = seg {
            let name = &b[off + 8..off + 24];
            if name.starts_with(b"__TEXT\0") {
                text = addr;
            }
            if !name.starts_with(b"__PAGEZERO") && !name.starts_with(b"__LINKEDIT") && mem > 0 {
                segs.push(Segment { addr, mem, data: b[fo..fo + fs].to_vec() });
            }
        }
        off += size;
    }
    let entry = text + entry_off.ok_or("no LC_MAIN")?;
    Ok(write_elf(&Image { machine, is64: true, entry, segs }))
}

fn write_elf(img: &Image) -> Vec<u8> {
    const PAGE: u64 = 0x10000; // large enough for every host page size
    let (eh, ph) = if img.is64 { (64, 56) } else { (52, 32) };
    let mut out = vec![0u8; eh + ph * img.segs.len()];
    let mut phdrs = vec![];
    for s in &img.segs {
        // File offset and address must be congruent modulo the page size.
        let want = (s.addr % PAGE) as usize;
        let mut off = out.len().next_multiple_of(PAGE as usize) + want;
        if s.data.is_empty() {
            off = want;
        }
        phdrs.push(off as u64);
        if !s.data.is_empty() {
            out.resize(off, 0);
            out.extend(&s.data);
        }
    }
    let mut h: Vec<u8> = vec![0x7f, b'E', b'L', b'F', if img.is64 { 2 } else { 1 }, 1, 1, 0];
    h.resize(16, 0);
    h.extend(2u16.to_le_bytes()); // ET_EXEC
    h.extend(img.machine.to_le_bytes());
    h.extend(1u32.to_le_bytes());
    let word = |h: &mut Vec<u8>, v: u64| {
        if img.is64 { h.extend(v.to_le_bytes()) } else { h.extend((v as u32).to_le_bytes()) }
    };
    word(&mut h, img.entry);
    word(&mut h, eh as u64); // e_phoff
    word(&mut h, 0); // e_shoff
    h.extend(0u32.to_le_bytes());
    for v in [eh as u16, ph as u16, img.segs.len() as u16, 0, 0, 0] {
        h.extend(v.to_le_bytes());
    }
    for (s, off) in img.segs.iter().zip(phdrs) {
        h.extend(1u32.to_le_bytes()); // PT_LOAD
        const RWX: u32 = 7;
        if img.is64 {
            h.extend(RWX.to_le_bytes());
        }
        word(&mut h, off);
        word(&mut h, s.addr);
        word(&mut h, s.addr);
        word(&mut h, s.data.len() as u64);
        word(&mut h, s.mem.max(s.data.len() as u64));
        if !img.is64 {
            h.extend(RWX.to_le_bytes());
        }
        word(&mut h, PAGE.min(0x1000));
    }
    out[..h.len()].copy_from_slice(&h);
    out
}
