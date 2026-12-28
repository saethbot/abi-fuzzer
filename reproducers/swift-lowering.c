struct S { int x; float y; };
int __attribute__((swiftcall)) second(struct S s) { return s.y; }
int test(void);
int main(void) { return test() != 2; }
