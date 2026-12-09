#include "testlib.h"
#include <chrono>
#include <thread>

// The profile arguments and APPES report are owned by stock testlib.
int main(int argc, char **argv) {
    registerInteraction(argc, argv);
    ensuref(inf.readToken() == "input", "input copy");
    ensuref(ans.readToken() == "answer", "answer copy");
    const std::string scenario = CPF_SCENARIO;
    if (scenario == "hold-before-dialogue")
        std::this_thread::sleep_for(std::chrono::seconds(30));
    if (scenario != "immediate") {
        std::cout << "hello" << std::endl;
        if (scenario == "eof-wa" && ouf.seekEof())
            quitf(_wa, "solution closed before replying");
        ensuref(ouf.readToken() == "hello", "dialogue reply");
    }
    tout << "session-output" << std::endl;
    if (scenario == "hold")
        std::this_thread::sleep_for(std::chrono::seconds(30));
    quitf(_ok, "session accepted");
}
