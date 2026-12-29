// Runs single instructions in QEMU's user mode, for scripts/qemu-fixtures.sh.
//
// A signal handler sets all registers, the flags and the PC for each case at
// once. The rest of the arena holds an instruction that is not allowed, so the
// next signal shows every register after one instruction, and where it landed.
// `Recording::run` in crates/isa-testing/src/recording.rs describes the input
// and the output.
typedef unsigned int u32;
typedef unsigned char u8;
enum { SA_SIGINFO = 4, SA_ONSTACK = 0x08000000 };

#if defined(__arm__)
// Words of `ucontext`: the registers from r0, and the CPSR.
enum { REGISTERS = 8, PC = 23, FLAGS = 24, FIRST = 0, LAST = 14 };
enum { FLAG_BITS = 0xf0000000 };
enum { EXIT = 1, READ = 3, WRITE = 4, SIGACTION = 174, SIGALTSTACK = 186, MPROTECT = 125 };
static long call(long number, long a, long b, long c, long d) {
  register long r0 __asm__("r0") = a, r1 __asm__("r1") = b;
  register long r2 __asm__("r2") = c, r3 __asm__("r3") = d;
  register long r7 __asm__("r7") = number;
  __asm__ volatile("svc 0" : "+r"(r0) : "r"(r1), "r"(r2), "r"(r3), "r"(r7) : "memory");
  return r0;
}
// The handler returns to it, to continue with the changed registers.
__attribute__((naked)) static void restore(void) {
  __asm__("mov r7, #173\n svc 0");
}
struct action { void *handler; u32 flags; void *restorer; u32 mask[2]; };
#define ACTION(handler) {handler, SA_SIGINFO | SA_ONSTACK | 0x04000000, restore, {0}}
#elif defined(__riscv)
// Words of `ucontext`: the PC, then the registers from x1. There are no flags.
enum { REGISTERS = 40, PC = 40, FLAGS = 40, FIRST = 1, LAST = 31 };
enum { FLAG_BITS = 0 };
enum { EXIT = 93, READ = 63, WRITE = 64, SIGACTION = 134, SIGALTSTACK = 132, MPROTECT = 226 };
static long call(long number, long a, long b, long c, long d) {
  register long a0 __asm__("a0") = a, a1 __asm__("a1") = b;
  register long a2 __asm__("a2") = c, a3 __asm__("a3") = d;
  register long a7 __asm__("a7") = number;
  __asm__ volatile("ecall" : "+r"(a0) : "r"(a1), "r"(a2), "r"(a3), "r"(a7) : "memory");
  return a0;
}
struct action { void *handler; u32 flags, mask[2]; };
#define ACTION(handler) {handler, SA_SIGINFO | SA_ONSTACK, {0}}
#endif

enum { ARENA_WORDS = 0x4000 / 4 };
static u32 arena[ARENA_WORDS] __attribute__((section(".arena"), aligned(4096)));
static u32 before[ARENA_WORDS];
static u8 stack[65536] __attribute__((aligned(16)));
static u32 filler;
// The result of the case that runs. A register that cannot be set keeps its
// value.
enum { HEADER = 36 };
static u32 result[HEADER + 2 * sizeof arena];

static void output(const void *data, u32 size) {
  for (const u8 *at = data; size;) {
    long done = call(WRITE, 1, (long)at, size, 0);
    if (done <= 0)
      call(EXIT, 1, 0, 0, 0);
    at += done;
    size -= done;
  }
}

// The next word of the file that is the standard input. Ends the program after
// the last one.
static u32 input(void) {
  static u32 buffer[1024];
  static u32 next, count;
  if (next == count) {
    long done = call(READ, 0, (long)buffer, sizeof buffer, 0);
    if (done <= 0 || done % 4)
      call(EXIT, done != 0, 0, 0, 0);
    next = 0;
    count = done / 4;
  }
  return buffer[next++];
}

static void report(int signal, const u32 *context) {
  u32 size = HEADER;
  result[0] = signal;
  result[1] = context[PC];
  result[2] = context[FLAGS] & FLAG_BITS;
  for (int i = FIRST; i <= LAST; i++)
    result[3 + i] = context[REGISTERS + i];
  for (u32 i = 0; i < ARENA_WORDS; i++)
    for (u32 byte = 0; arena[i] != before[i] && byte < 4; byte++)
      if (((u8 *)&arena[i])[byte] != ((u8 *)&before[i])[byte]) {
        result[size++] = (u32)&arena[i] + byte;
        result[size++] = ((u8 *)&arena[i])[byte];
      }
  result[35] = (size - HEADER) / 2;
  output(result, 4 * size);
}

static void handler(int signal, void *info, u32 *context) {
  if (filler)
    report(signal, context);
  else
    filler = input();
  for (u32 i = 0; i < ARENA_WORDS; i++)
    if (arena[i] != filler || before[i] != filler)
      arena[i] = before[i] = filler;
  u32 pc = input();
  context[FLAGS] = (context[FLAGS] & ~FLAG_BITS) | input();
  for (int i = 0; i < 32; i++) {
    result[3 + i] = input();
    if (i >= FIRST && i <= LAST)
      context[REGISTERS + i] = result[3 + i];
  }
  context[PC] = pc;
  for (u32 count = input(); count; count--) {
    u32 at = input();
    *(u8 *)at = input();
    u32 word = (at - (u32)arena) / 4;
    before[word] = arena[word];
  }
}

void _start(void) {
  struct { void *base; int flags; u32 size; } alternate = {stack, 0, sizeof stack};
  call(SIGALTSTACK, (long)&alternate, 0, 0, 0);
  call(MPROTECT, (long)arena, sizeof arena, 7, 0); // read, write and execute
  struct action action = ACTION(handler);
  static const int signals[] = {4, 5, 7, 11}; // ILL, TRAP, BUS, SEGV
  for (int i = 0; i < 4; i++)
    call(SIGACTION, signals[i], (long)&action, 0, 8);
  __builtin_trap();
}
