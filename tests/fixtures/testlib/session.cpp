#include "testlib.h"

int main(int argc, char **argv) {
#ifdef CPF_INTERACTOR
    registerInteraction(argc, argv);
    ensuref(inf.readToken() == "input", "input copy");
    ensuref(ans.readToken() == "answer", "answer copy");
    std::cout << "hello" << std::endl;
    ensuref(ouf.readToken() == "hello", "solution dialogue");
    tout << "session-output" << std::endl;
#else
    registerTestlibCmd(argc, argv);
    ensuref(inf.readToken() == "input", "input copy");
    ensuref(ans.readToken() == "answer", "answer copy");
    ensuref(ouf.readToken() == "session-output", "tout in output position");
#endif
    quitf(_ok, "connected profile");
}
