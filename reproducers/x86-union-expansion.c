union U { int a, b; } __attribute__((aligned(8)));
int second(union U u, int b) { return b; }
int test(void);
int main(void) { return test() != 2; }
