struct S { int x; };
int __attribute__((thiscall)) get(struct S s) { return s.x; }
int test(void);
int main(void) { return test() != 1; }
