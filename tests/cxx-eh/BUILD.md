Build (not cargo; a small test binary, source committed next to it):

    g++ -O2 -g -fno-pie -no-pie -o multicatch-O2 multicatch.cpp
    g++ -O0 -g -fno-pie -no-pie -o multicatch-O0 multicatch.cpp

The binaries are not committed (the global gitignore and the size); rebuild with the commands above.
Symbols: catcher, thrower, rethrower, MyErr::MyErr, Other::Other, sink (extern "C").
