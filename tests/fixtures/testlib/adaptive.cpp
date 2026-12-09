#include "testlib.h"

int main(int argc, char **argv) {
    registerInteraction(argc, argv);
    ensuref(inf.readToken() == "input", "input copy");
    ensuref(ans.readToken() == "answer", "answer copy");
    int low = 1, high = 100;
    while (low < high) {
        int guess = ouf.readInt(low, high, "guess");
        // Keep the larger legal interval; a fixed hidden answer is unnecessary.
        if (guess - low >= high - guess && guess > low) {
            high = guess - 1;
            std::cout << "<" << std::endl;
        } else {
            low = guess + 1;
            std::cout << ">" << std::endl;
        }
    }
    ensuref(ouf.readInt(low, high, "answer") == low, "unique answer");
    std::cout << "=" << std::endl;
    tout << "session-output" << std::endl;
#if CPF_OUTCOME == 1
    quitf(_wa, "adaptive rejection");
#elif CPF_OUTCOME == 2
    quitp(0.5, "adaptive points");
#else
    quitf(_ok, "adaptive accepted");
#endif
}
