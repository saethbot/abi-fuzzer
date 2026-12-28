struct S { char a[3], b; };
struct S get(void) { return (struct S){{1, 2, 3}, 4}; }
int test(void);
int main(void) { return test() != 4; }
