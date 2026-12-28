"""C++ programs printed in the guide and written by its capture recipes."""

SUM_GOOD = r"""#include <iostream>

int main() {
    long long a, b;
    std::cin >> a >> b;
    std::cout << a + b << '\n';
}
"""
SUM_BAD = SUM_GOOD.replace("a + b", "a - b")

BOUNDS_BAD = r"""#include <iostream>
#include <vector>
int main() {
    std::vector<int> values(1);
    values.reserve(8);
    volatile unsigned index = 3;
    volatile int bad = values[index];
    (void)bad;
    std::cout << 0 << '\n';
}
"""

WEIRD_GOOD = r"""#include <iostream>

int main() {
    long long n;
    std::cin >> n;
    while (n != 1) {
        std::cout << n << ' ';
        n = n % 2 == 0 ? n / 2 : 3 * n + 1;
    }
    std::cout << 1 << '\n';
}
"""
WEIRD_BAD = WEIRD_GOOD.replace("    std::cout << 1 << '\\n';\n", "")

PRODUCT_GOOD = r"""#include <iostream>

int main() {
    int a, b;
    std::cin >> a >> b;
    std::cout << (a * b % 2 == 0 ? "Even" : "Odd") << '\n';
}
"""
PRODUCT_BAD = PRODUCT_GOOD.replace("a * b % 2", "b % 2")

GENERATOR = r"""#include <iostream>
#include <random>
#include <string>

int main(int argc, char** argv) {
    if (argc != 3) return 1;
    unsigned size = std::stoul(argv[1]);
    if (size < 1 || size > 10000) return 1;
    std::mt19937 rng(static_cast<unsigned>(std::stoull(argv[2])));
    unsigned a = 1 + rng() % size;
    unsigned b = 1 + rng() % size;
    std::cout << a << ' ' << b << '\n';
}
"""

CHECKER = r"""#include <fstream>
#include <iterator>
#include <string>
#include <vector>

int main(int argc, char** argv) {
    if (argc < 6) return 3;
    std::ifstream actual(argv[2]), answer(argv[3]);
    std::ofstream report(argv[4]);
    if (!actual || !answer || !report) return 3;
    using Tokens = std::vector<std::string>;
    Tokens got{std::istream_iterator<std::string>(actual), {}};
    Tokens want{std::istream_iterator<std::string>(answer), {}};
    bool accepted = got == want;
    report << "<result outcome='" << (accepted ? "accepted" : "wrong-answer")
           << "'/>\n";
    return accepted ? 0 : 1;
}
"""
VALIDATOR = r"""#include <iostream>
#include <string>

int main() {
    long long a, b;
    std::string extra;
    if (!(std::cin >> a >> b) || (std::cin >> extra)) return 1;
    return -100 <= a && a <= 100 && -100 <= b && b <= 100 ? 0 : 1;
}
"""

GUESS_GOOD = r"""#include <iostream>
#include <string>

int main() {
    int lo = 1, hi = 100;
    for (int turn = 0; turn < 7; ++turn) {
        int mid = (lo + hi) / 2;
        std::cout << mid << std::endl;
        std::string reply;
        if (!(std::cin >> reply)) return 1;
        if (reply == "=") return 0;
        if (reply == ">") lo = mid + 1;
        else if (reply == "<") hi = mid - 1;
        else return 1;
    }
}
"""
GUESS_BAD = GUESS_GOOD.replace("lo = mid + 1", "lo = mid")

INTERACTOR = r"""#include <fstream>
#include <iostream>
#include <string>

int main(int argc, char** argv) {
    if (argc < 6) return 3;
    std::ifstream input(argv[1]);
    std::ofstream report(argv[4]);
    if (!report) return 3;
    auto finish = [&](const std::string& outcome, int code, const char* message) {
        report << "<result outcome='" << outcome << "'>" << message << "</result>\n";
        report.flush();
        return code;
    };
    int hidden;
    std::string extra;
    if (!(input >> hidden) || hidden < 1 || hidden > 100 || (input >> extra))
        return finish("fail", 3, "invalid hidden number");
    for (int turn = 0; turn < 7; ++turn) {
        int guess;
        if (!(std::cin >> guess) || guess < 1 || guess > 100)
            return finish("wrong-answer", 1, "missing or invalid guess");
        std::cout << (guess == hidden ? "=" : guess < hidden ? ">" : "<")
                  << std::endl;
        if (guess == hidden) return finish("accepted", 0, "guessed the number");
    }
    return finish("wrong-answer", 1, "guess limit exceeded");
}
"""

ADAPTIVE_INTERACTOR = r"""#include <algorithm>
#include <fstream>
#include <iostream>
#include <string>

int main(int argc, char** argv) {
    if (argc != 6) return 3;
    std::ofstream report(argv[4]);
    if (!report) return 3;
    auto finish = [&](const std::string& outcome, int code, const std::string& message) {
        report << "<result outcome='" << outcome << "'>" << message << "</result>\n";
        report.flush();
        return code;
    };
    int lo = 1, hi = 100;
    for (int turn = 1; turn <= 7; ++turn) {
        int guess;
        if (!(std::cin >> guess) || guess < 1 || guess > 100)
            return finish("wrong-answer", 1, "missing or invalid guess");
        if (lo == hi && guess == lo) {
            std::cout << "=" << std::endl;
            return finish("accepted", 0, "guessed the number in " +
                          std::to_string(turn) + " guesses");
        }
        int smaller = std::max(0, std::min(hi, guess - 1) - lo + 1);
        int larger = std::max(0, hi - std::max(lo, guess + 1) + 1);
        bool keep_larger = larger >= smaller;
        if (keep_larger) {
            lo = std::max(lo, guess + 1);
            std::cout << ">" << std::endl;
        } else {
            hi = std::min(hi, guess - 1);
            std::cout << "<" << std::endl;
        }
    }
    return finish("wrong-answer", 1, "guess limit exceeded; still consistent: " +
                  std::to_string(lo) + ".." + std::to_string(hi));
}
"""

GENERATOR_CONFIG = '''[languages.cpp-gen]
artifacts = { file = "gen" }
[languages.cpp-gen.build]
argv = ["g++", "-std=gnu++23", "-O2", "-Wall", "{sources}", "-o", "{artifact}"]
[languages.cpp-gen.run]
argv = ["{artifact}", "{size}"]
'''
STRESS_CONFIG = '''[stress]
generator = { sources = ["gen.cpp"], language = "cpp-gen" }
brute = { sources = ["brute.cpp"], language = "cpp" }
size = { min = 1, max = 8 }
shrink_seeds = 0
'''
INTERACTIVE_CONFIG = '''[check]
kind = "interactive"
answer = "none"

[check.interactive]
checking = "interactor"
mode = "relay"
interactor = { sources = ["interactor.cpp"], language = "cpp", profile = "testlib" }
'''
ADAPTIVE_CONFIG = INTERACTIVE_CONFIG
CHECKER_CONFIG = '''[check]
kind = "checker"
checker = { sources = ["checker.cpp"], language = "cpp", profile = "testlib" }
validator = { sources = ["validator.cpp"], language = "cpp", profile = "simple" }
'''


# Portable examples; users copy their judge's current published compiler flags.
SITE_CONFIG = '''[sites.codeforces.languages.cpp.build]
argv = ["g++", "-std=gnu++23", "-O2", "-DONLINE_JUDGE", "{sources}", "-o", "{artifact}"]

[sites.atcoder.languages.cpp.build]
argv = ["g++", "-std=gnu++20", "-O2", "-DATCODER", "{sources}", "-o", "{artifact}"]

[sites.codeforces.languages.cpp.profiles.debug.build]
argv = ["g++", "-std=gnu++23", "-g", "-DONLINE_JUDGE", "-D_GLIBCXX_ASSERTIONS", "{sources}", "-o", "{artifact}"]
'''

# The guide uses a local header and inliner instead of any personal dependency.
PERSONAL_HEADER = "// A tiny personal library.\nlong long add(long long a, long long b) { return a + b; }\n"
PERSONAL_SOURCE = SUM_GOOD.replace('#include <iostream>\n', '#include <iostream>\n#include "lib.hpp"\n').replace('a + b', 'add(a, b)')
STAND_IN_INLINER = '''from pathlib import Path
import sys

output, source, header, *second = map(Path, sys.argv[1:])
inline = source.read_text().replace('#include "lib.hpp"', header.read_text())
output.write_text("".join(line for line in inline.splitlines(keepends=True)
                          if not line.lstrip().startswith("//")))
if second:
    second[0].write_text(inline)
'''
SUBMIT_CONFIG = '''[languages.cpp.build]
argv = ["g++", "-std=c++17", "-O2", "-I/home/you/personal-library", "{sources}", "-o", "{artifact}"]

[languages.cpp.profiles.judge.build]
argv = ["g++", "-std=c++17", "-O2", "{sources}", "-o", "{artifact}"]

[languages.cpp.submit]
argv = ["python3", "/home/you/inline.py", "{submit_file}", "{solution_sources}", "/home/you/personal-library/lib.hpp", "{submit_dir}/full.cpp"]
profile = "judge"
'''
