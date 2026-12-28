struct S { int x; } __attribute__((aligned(16)));
int second(int a, struct S s) { return s.x; }
int test(void);
int main(void) { return test() != 2; }
