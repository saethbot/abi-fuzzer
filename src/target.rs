//! The targets under test, and how to compile, link and run for each of them.
//!
//! A "target" here is a rustc triple plus flags: ABI-relevant options such as `-Zregparm` or the
//! vector extension in use get their own entry, because they are separate ABIs.

/// Calling conventions that exist on both sides.
#[derive(
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Debug,
    PartialOrd,
    Ord,
    serde::Serialize,
    serde::Deserialize
)]
pub enum Conv {
    C,
    System,
    Sysv64,
    Win64,
    Efiapi,
    Stdcall,
    Fastcall,
    Thiscall,
    Vectorcall,
    Aapcs,
    Swift,
}

impl Conv {
    pub fn rust(self) -> &'static str {
        match self {
            Conv::C => "C",
            Conv::System => "system",
            Conv::Sysv64 => "sysv64",
            Conv::Win64 => "win64",
            Conv::Efiapi => "efiapi",
            Conv::Stdcall => "stdcall",
            Conv::Fastcall => "fastcall",
            Conv::Thiscall => "thiscall",
            Conv::Vectorcall => "vectorcall",
            Conv::Aapcs => "aapcs",
            Conv::Swift => "Swift",
        }
    }

    pub fn c(self, t: &Target) -> &'static str {
        match self {
            Conv::C => "",
            Conv::System if t.name.starts_with("i686-windows") => "__attribute__((stdcall))",
            Conv::System if t.name.ends_with("vexos") => "__attribute__((pcs(\"aapcs\")))",
            Conv::System => "",
            Conv::Sysv64 => "__attribute__((sysv_abi))",
            Conv::Win64 => "__attribute__((ms_abi))",
            Conv::Efiapi if t.rust.starts_with("x86_64") => "__attribute__((ms_abi))",
            Conv::Efiapi if t.file == "arm" => "__attribute__((pcs(\"aapcs\")))",
            Conv::Efiapi => "",
            Conv::Stdcall => "__attribute__((stdcall))",
            Conv::Fastcall => "__attribute__((fastcall))",
            Conv::Thiscall => "__attribute__((thiscall))",
            Conv::Vectorcall => "__attribute__((vectorcall))",
            Conv::Aapcs => "__attribute__((pcs(\"aapcs\")))",
            Conv::Swift => "__attribute__((swiftcall))",
        }
    }
}

/// How a linked program is executed.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Run {
    /// The host CPU runs it directly.
    Native,
    /// `qemu-<arch>-static <args>`.
    Qemu(&'static str, &'static [&'static str]),
    /// The built-in WebAssembly interpreter.
    Wasm,
    /// There is no way to execute this target here. The LLVM IR signatures that rustc and clang
    /// generate are compared instead; see `irsig.rs`.
    IrOnly,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Link {
    /// `ld.lld`.
    Elf,
    /// GNU ld with this emulation, for ELF flavours that lld does not support.
    Bfd(&'static str),
    /// `lld-link` with this `/machine:`. The image is then rewrapped as ELF, see `image.rs`.
    Pe(&'static str),
    /// `ld64.lld` with this `-arch`. Also rewrapped as ELF.
    MachO(&'static str),
    Wasm,
    None,
}

#[derive(Clone, Copy, Debug)]
pub struct Target {
    pub name: &'static str,
    pub rust: &'static str,
    pub clang: &'static str,
    pub rflags: &'static [&'static str],
    pub cflags: &'static [&'static str],
    pub convs: &'static [Conv],
    /// Vector sizes (in bytes) the ABI can pass, given the enabled target features.
    pub vec: &'static [u16],
    pub ptr: u32,
    pub link: Link,
    pub run: Run,
    /// The callconv file this target exists to cover, for reporting and scheduling.
    pub file: &'static str,
}

use Conv::*;
use Link::*;
use Run::{IrOnly, Native, Qemu};

const fn t(
    name: &'static str,
    rust: &'static str,
    clang: &'static str,
    file: &'static str,
) -> Target {
    Target {
        name,
        rust,
        clang,
        rflags: &[],
        cflags: &[],
        convs: &[C],
        vec: &[],
        ptr: 8,
        link: Elf,
        run: IrOnly,
        file,
    }
}

const X64: &[Conv] = &[C, C, Sysv64, Win64, Vectorcall, Efiapi, System];
const X64_SOFT: &[Conv] = &[C, C, Sysv64, Win64, Efiapi];
const X86: &[Conv] = &[C, C, Stdcall, Fastcall, Thiscall, Vectorcall, System, Efiapi];
const X86_NOSSE: &[Conv] = &[C, C, Stdcall, Fastcall, Thiscall];
const ARM: &[Conv] = &[C, C, Aapcs, System, Efiapi];

/// Every target. Order matters only for display.
pub const TARGETS: &[Target] = &[
    // ---- x86-64 ----
    Target {
        convs: X64,
        vec: &[16],
        run: Native,
        ..t("x86_64-linux", "x86_64-unknown-linux-gnu", "x86_64-unknown-linux-gnu", "x86_64")
    },
    Target {
        convs: X64,
        vec: &[16, 32],
        rflags: &["-Ctarget-feature=+avx2"],
        cflags: &["-mavx2"],
        run: Native,
        ..t("x86_64-linux-avx2", "x86_64-unknown-linux-gnu", "x86_64-unknown-linux-gnu", "x86_64")
    },
    Target {
        convs: X64,
        vec: &[16, 32, 64],
        rflags: &["-Ctarget-feature=+avx512f"],
        cflags: &["-mavx512f"],
        ..t("x86_64-linux-avx512", "x86_64-unknown-linux-gnu", "x86_64-unknown-linux-gnu", "x86_64")
    },
    Target {
        convs: X64_SOFT,
        rflags: &["-Ccode-model=small"],
        cflags: &["-msoft-float", "-mno-sse", "-mno-mmx", "-mno-80387", "-mno-red-zone"],
        run: Native,
        ..t("x86_64-softfloat", "x86_64-unknown-none", "x86_64-unknown-none-elf", "x86_win64")
    },
    Target {
        convs: X64,
        vec: &[16],
        link: Pe("x64"),
        run: Native,
        ..t("x86_64-windows-gnu", "x86_64-pc-windows-gnu", "x86_64-pc-windows-gnu", "x86_win64")
    },
    Target {
        convs: X64,
        vec: &[16],
        link: Pe("x64"),
        run: Native,
        ..t("x86_64-windows-msvc", "x86_64-pc-windows-msvc", "x86_64-pc-windows-msvc", "x86_win64")
    },
    Target {
        convs: &[C, C, Sysv64, Win64],
        vec: &[16],
        link: MachO("x86_64"),
        run: Native,
        ..t("x86_64-darwin", "x86_64-apple-darwin", "x86_64-apple-macosx11.0", "x86_64")
    },
    // ---- x86 ----
    Target {
        convs: X86,
        vec: &[16],
        ptr: 4,
        run: Native,
        ..t("i686-linux", "i686-unknown-linux-gnu", "i686-unknown-linux-gnu", "x86")
    },
    Target {
        convs: X86_NOSSE,
        ptr: 4,
        cflags: &["-march=pentium", "-mno-sse"],
        run: Native,
        ..t("i586-linux", "i586-unknown-linux-gnu", "i586-unknown-linux-gnu", "x86")
    },
    Target {
        convs: X86,
        vec: &[16],
        ptr: 4,
        rflags: &["-Zregparm=3"],
        cflags: &["-mregparm=3"],
        run: Native,
        ..t("i686-linux-regparm3", "i686-unknown-linux-gnu", "i686-unknown-linux-gnu", "x86")
    },
    Target {
        convs: X86,
        vec: &[16],
        ptr: 4,
        rflags: &["-Zregparm=1", "-Zreg-struct-return"],
        cflags: &["-mregparm=1", "-freg-struct-return"],
        run: Native,
        ..t("i686-linux-regstruct", "i686-unknown-linux-gnu", "i686-unknown-linux-gnu", "x86")
    },
    Target {
        convs: X86_NOSSE,
        ptr: 4,
        cflags: &["-msoft-float", "-mno-sse", "-mno-mmx", "-mno-80387"],
        run: Native,
        ..t("i686-softfloat", "i686-unknown-none", "i686-unknown-none-elf", "x86")
    },
    Target {
        convs: X86,
        vec: &[16],
        ptr: 4,
        link: Pe("x86"),
        run: Native,
        ..t("i686-windows-gnu", "i686-pc-windows-gnu", "i686-pc-windows-gnu", "x86_win32")
    },
    Target {
        convs: X86,
        vec: &[16],
        ptr: 4,
        link: Pe("x86"),
        run: Native,
        ..t("i686-windows-msvc", "i686-pc-windows-msvc", "i686-pc-windows-msvc", "x86_win32")
    },
    Target {
        convs: X86,
        vec: &[16],
        ptr: 4,
        rflags: &["-Zregparm=2", "-Zreg-struct-return"],
        cflags: &["-mregparm=2", "-freg-struct-return"],
        link: Pe("x86"),
        run: Native,
        ..t("i686-windows-regparm2", "i686-pc-windows-msvc", "i686-pc-windows-msvc", "x86_win32")
    },
    // 32-bit Mach-O cannot be linked by lld.
    Target {
        convs: &[C, C, Stdcall, Fastcall],
        vec: &[16],
        ptr: 4,
        link: None,
        ..t("i686-darwin", "i686-apple-darwin", "i686-apple-macosx10.12", "x86")
    },
    // ---- arm ----
    Target {
        vec: &[8, 16],
        run: Qemu("aarch64", &["-cpu", "max"]),
        ..t("aarch64-linux", "aarch64-unknown-linux-gnu", "aarch64-unknown-linux-gnu", "aarch64")
    },
    Target {
        vec: &[8, 16],
        run: Qemu("aarch64_be", &["-cpu", "max"]),
        ..t(
            "aarch64_be-linux",
            "aarch64_be-unknown-linux-gnu",
            "aarch64_be-unknown-linux-gnu",
            "aarch64",
        )
    },
    Target {
        cflags: &["-mgeneral-regs-only", "-mabi=aapcs-soft", "-mstrict-align"],
        run: Qemu("aarch64", &["-cpu", "max"]),
        ..t(
            "aarch64-softfloat",
            "aarch64-unknown-none-softfloat",
            "aarch64-unknown-none-elf",
            "aarch64",
        )
    },
    Target {
        convs: &[C, C, C, Swift],
        vec: &[8, 16],
        link: MachO("arm64"),
        run: Qemu("aarch64", &["-cpu", "max"]),
        ..t("aarch64-darwin", "aarch64-apple-darwin", "arm64-apple-macosx11.0", "aarch64")
    },
    Target {
        vec: &[8, 16],
        ptr: 4,
        link: MachO("arm64_32"),
        run: Qemu("aarch64", &["-cpu", "max"]),
        ..t("arm64_32-watchos", "arm64_32-apple-watchos", "arm64_32-apple-watchos8.0", "aarch64")
    },
    Target {
        vec: &[8, 16],
        link: Pe("arm64"),
        run: Qemu("aarch64", &["-cpu", "max"]),
        ..t("aarch64-windows", "aarch64-pc-windows-msvc", "aarch64-pc-windows-msvc", "aarch64")
    },
    Target {
        vec: &[8, 16],
        link: None,
        ..t("arm64ec-windows", "arm64ec-pc-windows-msvc", "arm64ec-pc-windows-msvc", "aarch64")
    },
    Target {
        convs: ARM,
        vec: &[8, 16],
        ptr: 4,
        rflags: &["-Ctarget-feature=+neon"],
        cflags: &["-mfpu=neon", "-marm"],
        run: Qemu("arm", &["-cpu", "max"]),
        ..t(
            "armv7-linux-hf",
            "armv7-unknown-linux-gnueabihf",
            "armv7-unknown-linux-gnueabihf",
            "arm",
        )
    },
    Target {
        convs: ARM,
        ptr: 4,
        cflags: &["-mfloat-abi=soft", "-marm"],
        run: Qemu("arm", &["-cpu", "max"]),
        ..t("arm-linux-soft", "arm-unknown-linux-gnueabi", "arm-unknown-linux-gnueabi", "arm")
    },
    Target {
        convs: ARM,
        ptr: 4,
        cflags: &["-mfloat-abi=soft", "-marm"],
        run: Qemu("armeb", &["-cpu", "max"]),
        ..t("armeb-linux-soft", "armeb-unknown-linux-gnueabi", "armeb-unknown-linux-gnueabi", "arm")
    },
    Target {
        convs: &[C, C, Aapcs],
        vec: &[8, 16],
        ptr: 4,
        link: None,
        ..t("armv7k-watchos", "armv7k-apple-watchos", "armv7k-apple-watchos5.0", "arm")
    },
    Target {
        convs: ARM,
        ptr: 4,
        link: None,
        cflags: &["-fshort-enums"],
        ..t("thumbv8m-none", "thumbv8m.main-none-eabihf", "thumbv8m.main-none-eabihf", "arm")
    },
    // VEXos is the only system where `extern "system"` differs from `extern "C"` on Arm.
    Target {
        convs: &[C, System],
        ptr: 4,
        link: None,
        cflags: &["-fshort-enums", "-mfpu=neon"],
        ..t("thumbv7a-vexos", "thumbv7a-vex-v5", "thumbv7a-none-eabihf", "arm")
    },
    // ---- riscv ----
    Target {
        cflags: &["-march=rv64gc", "-mabi=lp64d"],
        run: Qemu("riscv64", &["-cpu", "max"]),
        ..t("riscv64gc-linux", "riscv64gc-unknown-linux-gnu", "riscv64-unknown-linux-gnu", "riscv")
    },
    Target {
        cflags: &["-march=rv64imac", "-mabi=lp64", "-mcmodel=medany"],
        run: Qemu("riscv64", &["-cpu", "max"]),
        ..t("riscv64imac-none", "riscv64imac-unknown-none-elf", "riscv64-unknown-none-elf", "riscv")
    },
    Target {
        ptr: 4,
        cflags: &["-march=rv32gc", "-mabi=ilp32d"],
        run: Qemu("riscv32", &["-cpu", "max"]),
        ..t("riscv32gc-linux", "riscv32gc-unknown-linux-gnu", "riscv32-unknown-linux-gnu", "riscv")
    },
    Target {
        ptr: 4,
        cflags: &["-march=rv32imafc", "-mabi=ilp32f"],
        run: Qemu("riscv32", &["-cpu", "max"]),
        ..t(
            "riscv32imafc-none",
            "riscv32imafc-unknown-none-elf",
            "riscv32-unknown-none-elf",
            "riscv",
        )
    },
    Target {
        ptr: 4,
        cflags: &["-march=rv32imac", "-mabi=ilp32"],
        run: Qemu("riscv32", &["-cpu", "max"]),
        ..t("riscv32imac-none", "riscv32imac-unknown-none-elf", "riscv32-unknown-none-elf", "riscv")
    },
    Target {
        ptr: 4,
        cflags: &["-march=rv32e", "-mabi=ilp32e"],
        run: Qemu("riscv32", &["-cpu", "rv32e"]),
        ..t("riscv32e-none", "riscv32e-unknown-none-elf", "riscv32-unknown-none-elf", "riscv")
    },
    // ---- loongarch ----
    Target {
        vec: &[16],
        cflags: &["-mlsx"],
        run: Qemu("loongarch64", &["-cpu", "max"]),
        ..t(
            "loongarch64-linux",
            "loongarch64-unknown-linux-gnu",
            "loongarch64-unknown-linux-gnu",
            "loongarch",
        )
    },
    Target {
        vec: &[16, 32],
        rflags: &["-Ctarget-feature=+lasx"],
        cflags: &["-mlasx"],
        run: Qemu("loongarch64", &["-cpu", "max"]),
        ..t(
            "loongarch64-linux-lasx",
            "loongarch64-unknown-linux-gnu",
            "loongarch64-unknown-linux-gnu",
            "loongarch",
        )
    },
    Target {
        cflags: &["-mabi=lp64s", "-msoft-float", "-mno-lsx"],
        run: Qemu("loongarch64", &["-cpu", "max"]),
        ..t(
            "loongarch64-softfloat",
            "loongarch64-unknown-none-softfloat",
            "loongarch64-unknown-none-elf",
            "loongarch",
        )
    },
    Target {
        ptr: 4,
        link: None,
        cflags: &["-mabi=ilp32d"],
        ..t(
            "loongarch32-none",
            "loongarch32-unknown-none",
            "loongarch32-unknown-none-elf",
            "loongarch",
        )
    },
    // ---- powerpc ----
    Target {
        // Not like Linux: it ignores empty structs.
        ptr: 4,
        link: None,
        ..t("powerpc-netbsd", "powerpc-unknown-netbsd", "powerpc-unknown-netbsd", "powerpc")
    },
    Target {
        ptr: 4,
        run: Qemu("ppc", &["-cpu", "7447A"]),
        ..t("powerpc-linux", "powerpc-unknown-linux-gnu", "powerpc-unknown-linux-gnu", "powerpc")
    },
    Target {
        ptr: 4,
        cflags: &["-mspe"],
        run: Qemu("ppc", &["-cpu", "e500v2"]),
        ..t(
            "powerpc-linux-spe",
            "powerpc-unknown-linux-gnuspe",
            "powerpc-unknown-linux-gnu",
            "powerpc",
        )
    },
    Target {
        vec: &[16],
        rflags: &["-Ctarget-feature=+altivec"],
        cflags: &["-maltivec", "-mabi=elfv1"],
        link: Bfd("elf64ppc"),
        run: Qemu("ppc64", &["-cpu", "power9"]),
        ..t(
            "powerpc64-linux-v1",
            "powerpc64-unknown-linux-gnu",
            "powerpc64-unknown-linux-gnu",
            "powerpc64",
        )
    },
    Target {
        vec: &[16],
        rflags: &["-Ctarget-feature=+altivec"],
        cflags: &["-maltivec", "-mabi=elfv2"],
        run: Qemu("ppc64", &["-cpu", "power9"]),
        ..t(
            "powerpc64-musl-v2",
            "powerpc64-unknown-linux-musl",
            "powerpc64-unknown-linux-musl",
            "powerpc64",
        )
    },
    Target {
        vec: &[16],
        run: Qemu("ppc64le", &["-cpu", "power9"]),
        ..t(
            "powerpc64le-linux",
            "powerpc64le-unknown-linux-gnu",
            "powerpc64le-unknown-linux-gnu",
            "powerpc64",
        )
    },
    Target {
        link: None,
        ..t("powerpc64-aix", "powerpc64-ibm-aix", "powerpc64-ibm-aix7.2", "powerpc64")
    },
    // ---- s390x ----
    Target {
        run: Qemu("s390x", &["-cpu", "max"]),
        cflags: &["-march=z10"],
        ..t("s390x-linux", "s390x-unknown-linux-gnu", "s390x-unknown-linux-gnu", "s390x")
    },
    Target {
        vec: &[1, 2, 4, 8, 16],
        rflags: &["-Ctarget-cpu=z13"],
        cflags: &["-march=z13"],
        run: Qemu("s390x", &["-cpu", "max"]),
        ..t("s390x-linux-z13", "s390x-unknown-linux-gnu", "s390x-unknown-linux-gnu", "s390x")
    },
    Target {
        cflags: &["-march=z10", "-msoft-float", "-mno-vx"],
        run: Qemu("s390x", &["-cpu", "max"]),
        ..t("s390x-softfloat", "s390x-unknown-none-softfloat", "s390x-unknown-linux-gnu", "s390x")
    },
    // ---- mips ----
    Target {
        ptr: 4,
        run: Qemu("mips", &["-cpu", "24Kf"]),
        ..t("mips-linux", "mips-unknown-linux-gnu", "mips-unknown-linux-gnu", "mips")
    },
    Target {
        ptr: 4,
        run: Qemu("mipsel", &["-cpu", "24Kf"]),
        ..t("mipsel-linux", "mipsel-unknown-linux-gnu", "mipsel-unknown-linux-gnu", "mips")
    },
    Target {
        run: Qemu("mips64", &["-cpu", "MIPS64R2-generic"]),
        ..t(
            "mips64-linux",
            "mips64-unknown-linux-gnuabi64",
            "mips64-unknown-linux-gnuabi64",
            "mips64",
        )
    },
    Target {
        run: Qemu("mips64el", &["-cpu", "MIPS64R2-generic"]),
        ..t(
            "mips64el-linux",
            "mips64el-unknown-linux-gnuabi64",
            "mips64el-unknown-linux-gnuabi64",
            "mips64",
        )
    },
    // ---- sparc ----
    Target {
        run: Qemu("sparc64", &[]),
        ..t("sparc64-linux", "sparc64-unknown-linux-gnu", "sparc64-unknown-linux-gnu", "sparc64")
    },
    Target {
        ptr: 4,
        cflags: &["-mcpu=v9", "-mv8plus"],
        link: Bfd("elf32_sparc"),
        run: Qemu("sparc32plus", &[]),
        ..t("sparc-linux", "sparc-unknown-linux-gnu", "sparc-unknown-linux-gnu", "sparc")
    },
    // ---- the rest ----
    Target {
        ptr: 4,
        run: Qemu("hexagon", &[]),
        cflags: &["-mcpu=hexagonv60", "-G0"],
        ..t("hexagon-linux", "hexagon-unknown-linux-musl", "hexagon-unknown-linux-musl", "hexagon")
    },
    Target {
        ptr: 4,
        run: Qemu("hexagon", &[]),
        cflags: &["-mcpu=hexagonv60", "-G0"],
        ..t("hexagon-none", "hexagon-unknown-none-elf", "hexagon-unknown-none-elf", "hexagon")
    },
    Target {
        ptr: 4,
        cflags: &["-mcpu=M68020"],
        link: Bfd("m68kelf"),
        run: Qemu("m68k", &["-cpu", "m68040"]),
        ..t("m68k-linux", "m68k-unknown-linux-gnu", "m68k-unknown-linux-gnu", "m68k")
    },
    Target {
        ptr: 4,
        link: None,
        ..t("csky-linux", "csky-unknown-linux-gnuabiv2", "csky-unknown-linux-gnu", "csky")
    },
    Target {
        ptr: 4,
        link: None,
        ..t("xtensa-none", "xtensa-esp32-none-elf", "xtensa-none-elf", "xtensa")
    },
    Target {
        ptr: 4,
        link: Wasm,
        run: Run::Wasm,
        ..t("wasm32", "wasm32-unknown-unknown", "wasm32-unknown-unknown", "wasm")
    },
    Target {
        ptr: 4,
        vec: &[16],
        rflags: &["-Ctarget-feature=+simd128"],
        cflags: &["-msimd128"],
        link: Wasm,
        run: Run::Wasm,
        ..t("wasm32-simd", "wasm32-unknown-unknown", "wasm32-unknown-unknown", "wasm")
    },
    Target {
        link: Wasm,
        run: Run::Wasm,
        ..t("wasm64", "wasm64-unknown-unknown", "wasm64-unknown-unknown", "wasm")
    },
    Target { link: None, ..t("bpf", "bpfel-unknown-none", "bpfel-unknown-none", "bpf") },
    Target { link: None, ..t("nvptx64", "nvptx64-nvidia-cuda", "nvptx64-nvidia-cuda", "nvptx64") },
    Target {
        link: None,
        rflags: &["-Ctarget-cpu=gfx900"],
        cflags: &["-mcpu=gfx900", "-nogpulib"],
        ..t("amdgcn", "amdgcn-amd-amdhsa", "amdgcn-amd-amdhsa", "amdgpu")
    },
    Target {
        ptr: 2,
        link: None,
        rflags: &["-Ctarget-cpu=atmega328p"],
        cflags: &["-mmcu=atmega328p"],
        ..t("avr", "avr-none", "avr-unknown-unknown", "avr")
    },
    Target { ptr: 2, link: None, ..t("msp430", "msp430-none-elf", "msp430-none-elf", "msp430") },
];

impl Target {
    pub fn get(name: &str) -> Option<&'static Target> {
        TARGETS.iter().find(|t| t.name == name)
    }

    /// Whether code may be compiled without position independence. Mach-O, AIX and wasm have their
    /// own rules, which the compilers know best.
    pub fn static_reloc(&self) -> bool {
        !matches!(self.link, Link::MachO(_) | Link::Wasm)
            && !["apple", "aix"].iter().any(|s| self.rust.contains(s))
    }

    /// The optimization level to use instead of `level`. Without optimizations, LLVM's M68k backend
    /// miscompiles things that have nothing to do with ABIs; see NOTES.md.
    pub fn opt(&self, level: u8) -> u8 {
        if self.file == "m68k" { level.max(1) } else { level }
    }

    pub fn executes(&self) -> bool {
        self.run != IrOnly
    }

    /// Whether `_Complex x87` / `long double` style 80-bit floats exist.
    pub fn is_x86(&self) -> bool {
        ["x86_64", "i686", "i586"].iter().any(|p| self.rust.starts_with(p))
    }
}
