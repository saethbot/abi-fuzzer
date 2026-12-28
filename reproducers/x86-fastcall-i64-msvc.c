int __attribute__((fastcall)) second(long long a, int b) { return b; }
int test(void);
int main(void) { return test() != 2; }
