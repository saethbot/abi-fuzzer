// Freestanding runtime for test programs: entry point, output, and the handful of support routines
// the compilers expect to exist. Programs run directly under Linux or qemu-user with no libc, so
// that adding a target needs nothing but a compiler and a linker.
//
// Output protocol, parsed by `run.rs`:
//   F <id>     check <id> failed
//   D <count>  finished normally after performing <count> checks
#include "rt.h"

extern void abi_main(void);

const u8 ABI_ANCHOR = 0x5a;
void abi_anchor_fn(void) {}

#ifdef __wasm__
__attribute__((import_module("abi"), import_name("out"))) extern void host_out(u32 kind, u32 val);

static u32 checks, fails;
void abi_check(word ok, word id) {
  checks++;
  if (!ok && fails++ < 64)
    host_out('F', id);
}
void abi_eq(word hi, word lo, word want_hi, word want_lo, word id) {
  abi_check(hi == want_hi && lo == want_lo, id);
}
__attribute__((export_name("run"))) void run(void) {
  abi_main();
  host_out('D', checks);
}
#else

// ---- system calls -----------------------------------------------------------------------------

static long sys3(long nr, long a, long b, long c) {
#if defined(__x86_64__) && !defined(__arm64ec__)
  long r;
  __asm__ volatile("syscall" : "=a"(r) : "a"(nr), "D"(a), "S"(b), "d"(c) : "rcx", "r11", "memory");
  return r;
#elif defined(__i386__)
  long r;
  __asm__ volatile("int $0x80" : "=a"(r) : "a"(nr), "b"(a), "c"(b), "d"(c) : "memory");
  return r;
#elif defined(__aarch64__) || defined(__arm64ec__)
  register u64 x8 __asm__("x8") = nr;
  register u64 x0 __asm__("x0") = a;
#if defined(__arm64ec__) || defined(_WIN32)
  register u64 x1 __asm__("x1") = (u64)(u32)b; // `long` is 32 bits; images are based below 4 GiB
#else
  register u64 x1 __asm__("x1") = b;
#endif
  register u64 x2 __asm__("x2") = c;
  __asm__ volatile("svc #0" : "+r"(x0) : "r"(x8), "r"(x1), "r"(x2) : "memory");
  return x0;
#elif defined(__arm__)
  // r7 may be the frame pointer in Thumb code, so it cannot be named as an operand.
  register long r0 __asm__("r0") = a;
  register long r1 __asm__("r1") = b;
  register long r2 __asm__("r2") = c;
  register long r3 __asm__("r3") = nr;
  __asm__ volatile("push {r7}\n mov r7, r3\n svc #0\n pop {r7}"
                   : "+r"(r0) : "r"(r1), "r"(r2), "r"(r3) : "memory");
  return r0;
#elif defined(__riscv)
#ifdef __riscv_e
  register long a7 __asm__("t0") = nr; // RVE has no a7; qemu's rv32e ABI uses t0
#else
  register long a7 __asm__("a7") = nr;
#endif
  register long a0 __asm__("a0") = a;
  register long a1 __asm__("a1") = b;
  register long a2 __asm__("a2") = c;
  __asm__ volatile("ecall" : "+r"(a0) : "r"(a7), "r"(a1), "r"(a2) : "memory");
  return a0;
#elif defined(__loongarch__)
  register long a7 __asm__("$a7") = nr;
  register long a0 __asm__("$a0") = a;
  register long a1 __asm__("$a1") = b;
  register long a2 __asm__("$a2") = c;
  __asm__ volatile("syscall 0" : "+r"(a0) : "r"(a7), "r"(a1), "r"(a2)
                   : "$t0", "$t1", "$t2", "$t3", "$t4", "$t5", "$t6", "$t7", "$t8", "memory");
  return a0;
#elif defined(__powerpc__)
  register long r0 __asm__("r0") = nr;
  register long r3 __asm__("r3") = a;
  register long r4 __asm__("r4") = b;
  register long r5 __asm__("r5") = c;
  __asm__ volatile("sc" : "+r"(r0), "+r"(r3), "+r"(r4), "+r"(r5) :
                   : "cr0", "ctr", "r6", "r7", "r8", "r9", "r10", "r11", "r12", "memory");
  return r3;
#elif defined(__s390x__)
  register long r1 __asm__("r1") = nr;
  register long r2 __asm__("r2") = a;
  register long r3 __asm__("r3") = b;
  register long r4 __asm__("r4") = c;
  __asm__ volatile("svc 0" : "+r"(r2) : "r"(r1), "r"(r3), "r"(r4) : "memory");
  return r2;
#elif defined(__mips__)
  register long v0 __asm__("$2") = nr;
  register long a0 __asm__("$4") = a;
  register long a1 __asm__("$5") = b;
  register long a2 __asm__("$6") = c;
  register long a3 __asm__("$7");
  __asm__ volatile("syscall" : "+r"(v0), "=r"(a3) : "r"(a0), "r"(a1), "r"(a2)
                   : "$1", "$3", "$8", "$9", "$10", "$11", "$12", "$13", "$14", "$15", "$24",
                     "$25", "memory");
  return v0;
#elif defined(__sparc__)
  register long g1 __asm__("g1") = nr;
  register long o0 __asm__("o0") = a;
  register long o1 __asm__("o1") = b;
  register long o2 __asm__("o2") = c;
#ifdef __arch64__
  __asm__ volatile("ta 0x6d" : "+r"(o0) : "r"(g1), "r"(o1), "r"(o2) : "memory");
#else
  __asm__ volatile("ta 0x10" : "+r"(o0) : "r"(g1), "r"(o1), "r"(o2) : "memory");
#endif
  return o0;
#elif defined(__hexagon__)
  register long r6 __asm__("r6") = nr;
  register long r0 __asm__("r0") = a;
  register long r1 __asm__("r1") = b;
  register long r2 __asm__("r2") = c;
  __asm__ volatile("trap0(#1)" : "+r"(r0) : "r"(r6), "r"(r1), "r"(r2) : "memory");
  return r0;
#elif defined(__m68k__)
  register long d0 __asm__("d0") = nr;
  register long d1 __asm__("d1") = a;
  register long d2 __asm__("d2") = b;
  register long d3 __asm__("d3") = c;
  __asm__ volatile("trap #0" : "+r"(d0) : "r"(d1), "r"(d2), "r"(d3) : "memory");
  return d0;
#elif defined(__XTENSA__)
  register long a2 __asm__("a2") = nr;
  register long a6 __asm__("a6") = a;
  register long a3 __asm__("a3") = b;
  register long a4 __asm__("a4") = c;
  __asm__ volatile("syscall" : "+r"(a2) : "r"(a6), "r"(a3), "r"(a4) : "memory");
  return a2;
#else
#error "no system call sequence for this architecture"
#endif
}

#if defined(__x86_64__) && !defined(__arm64ec__)
#define NR_write 1
#define NR_exit_group 231
#elif defined(__i386__)
#define NR_write 4
#define NR_exit_group 252
#elif defined(__arm__)
#define NR_write 4
#define NR_exit_group 248
#elif defined(__powerpc__)
#define NR_write 4
#define NR_exit_group 234
#elif defined(__s390x__)
#define NR_write 4
#define NR_exit_group 248
#elif defined(__mips__) && defined(__mips64)
#define NR_write 5001
#define NR_exit_group 5205
#elif defined(__mips__)
#define NR_write 4004
#define NR_exit_group 4246
#elif defined(__sparc__)
#define NR_write 4
#define NR_exit_group 188
#elif defined(__m68k__)
#define NR_write 4
#define NR_exit_group 247
#elif defined(__XTENSA__)
#define NR_write 13
#define NR_exit_group 119
#else // the generic table: aarch64, riscv, loongarch, hexagon
#define NR_write 64
#define NR_exit_group 94
#endif

// ---- output -----------------------------------------------------------------------------------

static char buf[1024];
static u32 len, checks, fails;

static void put(char kind, u32 v) {
  buf[len++] = kind;
  buf[len++] = ' ';
  // Kept simple on purpose. LLVM's m68k backend miscompiles the usual loop with a small array.
  for (int shift = 28; shift >= 0; shift -= 4) {
    u32 d = v >> shift & 15;
    buf[len++] = d < 10 ? '0' + d : 'a' - 10 + d;
  }
  buf[len++] = '\n';
}

static void flush(void) {
  sys3(NR_write, 1, (long)(__UINTPTR_TYPE__)buf, len);
  len = 0;
}

void abi_check(word ok, word id) {
  checks++;
  if (!ok && fails++ < 64) {
    put('F', id);
    // Flush eagerly: the program may well crash next, and what failed first is the best clue.
    flush();
  }
}

void abi_eq(word hi, word lo, word want_hi, word want_lo, word id) {
  abi_check(hi == want_hi && lo == want_lo, id);
}

__attribute__((used, noreturn)) void abi_start(void) {
  abi_main();
  put('D', checks);
  flush();
  sys3(NR_exit_group, 0, 0, 0);
  __builtin_trap();
}

// ---- entry point ------------------------------------------------------------------------------
// The kernel (or qemu) enters with an aligned stack pointer and nothing else set up.

#if defined(__x86_64__) && defined(_WIN32) && !defined(__arm64ec__)
__asm__(".text\n.globl _start\n_start:\n xorl %ebp, %ebp\n andq $-16, %rsp\n subq $32, %rsp\n"
        " callq abi_start\n");
#elif defined(__x86_64__) && defined(__APPLE__)
__asm__(".text\n.globl _start\n_start:\n xorl %ebp, %ebp\n andq $-16, %rsp\n callq _abi_start\n");
#elif defined(__x86_64__) && !defined(__arm64ec__)
__asm__(".text\n.globl _start\n_start:\n xorl %ebp, %ebp\n andq $-16, %rsp\n callq abi_start\n");
#elif defined(__i386__) && defined(_WIN32)
__asm__(".text\n.globl __start\n__start:\n xorl %ebp, %ebp\n andl $-16, %esp\n calll _abi_start\n");
#elif defined(__i386__)
__asm__(".text\n.globl _start\n_start:\n xorl %ebp, %ebp\n andl $-16, %esp\n calll abi_start\n");
#elif defined(__aarch64__) && defined(__APPLE__) && defined(__ILP32__)
// Pointers are 32 bits wide, but Linux puts the stack far above 4 GiB. Use one inside the image.
__attribute__((used, aligned(16))) char abi_stack[1 << 20];
__asm__(".text\n.globl _start\n.p2align 2\n_start:\n mov x29, #0\n"
        " adrp x0, _abi_stack@PAGE + 0x100000\n add x0, x0, _abi_stack@PAGEOFF\n mov sp, x0\n"
        " bl _abi_start\n");
#elif defined(__aarch64__) && defined(__APPLE__)
__asm__(".text\n.globl _start\n.p2align 2\n_start:\n mov x29, #0\n bl _abi_start\n");
#elif defined(__arm64ec__)
__asm__(".text\n.globl \"#_start\"\n.p2align 2\n\"#_start\":\n mov x29, #0\n bl \"#abi_start\"\n");
#elif defined(__aarch64__)
__asm__(".text\n.globl _start\n.p2align 2\n_start:\n mov x29, #0\n bl abi_start\n");
#elif defined(__arm__) && defined(__APPLE__)
__asm__(".text\n.globl _start\n.p2align 2\n.code 16\n.thumb_func _start\n_start:\n"
        " mov r7, #0\n bl _abi_start\n");
#elif defined(__arm__)
__asm__(".text\n.globl _start\n.p2align 2\n.type _start, %function\n.arm\n_start:\n"
        " mov r11, #0\n bl abi_start\n");
#elif defined(__riscv)
__asm__(".text\n.globl _start\n_start:\n li s0, 0\n andi sp, sp, -16\n call abi_start\n");
#elif defined(__loongarch__)
__asm__(".text\n.globl _start\n_start:\n move $fp, $zero\n bl abi_start\n");
#elif defined(__powerpc64__) && defined(_CALL_ELF) && _CALL_ELF == 2
__asm__(".text\n.globl _start\n.type _start, @function\n_start:\n"
        " addis 2, 12, .TOC.-_start@ha\n addi 2, 2, .TOC.-_start@l\n"
        " .localentry _start, .-_start\n"
        " clrrdi 1, 1, 4\n li 0, 0\n stdu 0, -128(1)\n mtlr 0\n bl abi_start\n nop\n");
#elif defined(__powerpc64__)
// ELFv1: `_start` names a function descriptor, whose TOC entry the loader puts in r2.
__asm__(".section .opd,\"aw\"\n.p2align 3\n.globl _start\n_start:\n"
        " .quad .L_start, .TOC.@tocbase, 0\n"
        ".text\n.L_start:\n clrrdi 1, 1, 4\n li 0, 0\n stdu 0, -128(1)\n mtlr 0\n"
        " bl abi_start\n nop\n");
#elif defined(__powerpc__)
__asm__(".text\n.globl _start\n_start:\n clrrwi 1, 1, 4\n li 0, 0\n stwu 0, -16(1)\n mtlr 0\n"
        " bl abi_start\n");
#elif defined(__s390x__)
__asm__(".text\n.globl _start\n_start:\n lghi %r11, 0\n aghi %r15, -160\n brasl %r14, abi_start\n");
#elif defined(__mips__) && defined(__mips64)
__asm__(".text\n.set noreorder\n.globl __start\n.globl _start\n__start:\n_start:\n"
        " move $30, $0\n move $31, $0\n daddiu $29, $29, -32\n"
        // Not `dla`, which would load the address through a $gp that is not set up yet.
        " lui $25, %hi(abi_start)\n daddiu $25, $25, %lo(abi_start)\n jalr $25\n"
        " nop\n.set reorder\n");
#elif defined(__mips__)
__asm__(".text\n.set noreorder\n.globl __start\n.globl _start\n__start:\n_start:\n"
        " move $30, $0\n move $31, $0\n addiu $29, $29, -32\n la $25, abi_start\n jalr $25\n"
        " nop\n.set reorder\n");
#elif defined(__sparc__) && defined(__arch64__)
__asm__(".text\n.globl _start\n_start:\n mov %g0, %fp\n sub %sp, 192, %sp\n call abi_start\n nop\n");
#elif defined(__sparc__)
__asm__(".text\n.globl _start\n_start:\n mov %g0, %fp\n sub %sp, 96, %sp\n call abi_start\n nop\n");
#elif defined(__hexagon__)
__asm__(".text\n.globl _start\n_start:\n { r30 = #0 }\n { call abi_start }\n");
#elif defined(__m68k__)
__asm__(".text\n.globl _start\n_start:\n suba.l %a6, %a6\n jsr abi_start\n");
#elif defined(__XTENSA__)
__asm__(".text\n.globl _start\n.p2align 2\n_start:\n movi a0, 0\n call4 abi_start\n");
#else
#error "no entry point for this architecture"
#endif

// ---- compiler support -------------------------------------------------------------------------

typedef __SIZE_TYPE__ usize;

// What `__builtin_trap` becomes on targets without a trap instruction.
__attribute__((noreturn)) void abort(void) {
  sys3(NR_exit_group, 99, 0, 0);
  for (;;)
    ;
}

void *memcpy(void *restrict d, const void *restrict s, usize n) {
  volatile u8 *dp = d;
  const u8 *sp = s;
  while (n--)
    *dp++ = *sp++;
  return d;
}
void *memmove(void *d, const void *s, usize n) {
  volatile u8 *dp = d;
  const u8 *sp = s;
  if (dp < sp)
    while (n--)
      *dp++ = *sp++;
  else
    while (n--)
      dp[n] = sp[n];
  return d;
}
void *memset(void *d, int c, usize n) {
  volatile u8 *dp = d;
  while (n--)
    *dp++ = c;
  return d;
}
#ifdef __APPLE__
// LLVM turns loops into calls of these on macOS.
#define MEMSET_PATTERN(size) \
  void memset_pattern##size(void *d, const void *p, usize n) { \
    for (usize i = 0; i < n; i++) \
      ((volatile u8 *)d)[i] = ((const u8 *)p)[i % size]; \
  }
MEMSET_PATTERN(4)
MEMSET_PATTERN(8)
MEMSET_PATTERN(16)
#endif
int memcmp(const void *a, const void *b, usize n) {
  const volatile u8 *x = a, *y = b;
  for (; n--; x++, y++)
    if (*x != *y)
      return *x - *y;
  return 0;
}
int bcmp(const void *a, const void *b, usize n) { return memcmp(a, b, n); }

#ifdef _WIN32
int _fltused = 0;
// Linux grows the stack on demand, so the probes have nothing to do beyond their register contract.
#if defined(__i386__)
// _chkstk / _alloca: subtract eax from esp.
__asm__(".text\n.globl __chkstk\n.globl __alloca\n.globl ___chkstk_ms\n"
        "__chkstk:\n__alloca:\n"
        " pushl %ecx\n leal 8(%esp), %ecx\n subl %eax, %ecx\n" // ecx = new esp
        " movl %esp, %eax\n movl %ecx, %esp\n movl (%eax), %ecx\n movl 4(%eax), %eax\n"
        " jmpl *%eax\n"
        "___chkstk_ms:\n retl\n");
#elif defined(__arm64ec__)
__asm__(".text\n.globl \"#__chkstk_arm64ec\"\n.p2align 2\n\"#__chkstk_arm64ec\":\n ret\n");
#elif defined(__aarch64__)
__asm__(".text\n.globl __chkstk\n.p2align 2\n__chkstk:\n ret\n");
#elif defined(__x86_64__)
__asm__(".text\n.globl __chkstk\n.globl ___chkstk_ms\n__chkstk:\n___chkstk_ms:\n retq\n");
#endif
#endif

#endif // !__wasm__
