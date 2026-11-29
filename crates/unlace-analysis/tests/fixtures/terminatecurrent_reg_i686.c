#include <windows.h>
__declspec(noinline) void fastfail_reg(unsigned code)
{
    if (!IsDebuggerPresent())
        OutputDebugStringA("watson");
    TerminateProcess(GetCurrentProcess(), code);
    OutputDebugStringA("after");
}
__declspec(noinline) int checked(int x, unsigned code)
{
    if (x < 0)
        fastfail_reg(code);
    return x * 3;
}
int main(int argc, char **argv)
{
    (void)argv;
    return checked(argc - 2, (unsigned)argc * 7u);
}
