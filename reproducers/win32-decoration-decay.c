int __attribute__((stdcall)) first(int s[4]) { return s[0]; }
int test(void);
int main(void) { return test() != 1; }
