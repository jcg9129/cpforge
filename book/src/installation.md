# Install cpf

Install the archive for your operating system and CPU. Open the
[releases page](https://github.com/jcg9129/cpforge/releases) and choose a
published release. Download its `.tar.gz` and matching `.tar.gz.sha256` file.
If there is no published release, build from source below.

For example, for version `v0.4.0` on x86-64 Linux, run these commands in the
directory containing the two downloaded files. Use the version you download
in both file names:

```sh
sha256sum -c cpf-v0.4.0-x86_64-unknown-linux-gnu.tar.gz.sha256
tar -xzf cpf-v0.4.0-x86_64-unknown-linux-gnu.tar.gz
mkdir -p "$HOME/.local/bin"
cp cpf-v0.4.0-x86_64-unknown-linux-gnu/cpf "$HOME/.local/bin/"
export PATH="$HOME/.local/bin:$PATH"
cpf --version
```

![cpf prints its version](images/generated/version.svg)

On macOS use `shasum -a 256 -c` in place of `sha256sum -c`. Choose
`aarch64-apple-darwin` for Apple silicon or `x86_64-apple-darwin` for Intel.
Linux also has an `aarch64-unknown-linux-gnu` archive. A matching checksum
checks the downloaded bytes; stop if verification fails. Extract only after
it passes. Add the PATH line to your shell startup file to keep it.
The archives include licenses and third-party notices.

You also need the toolchain for your solution: `g++` for the built-in C++
profile, `python3` for Python, or `javac` and `java` for Java. The built-in
C++ build uses `-std=gnu++23`. See the
[declared platform floor](https://github.com/jcg9129/cpforge/blob/main/README.md#declared-platform-floor)
for OS versions; these minimums are declared, not fully verified.

To build from source, install Rust **1.88 or newer**, Git and your system's
native linker. Rust 1.88 is the MSRV in `Cargo.toml`:

```sh
git clone https://github.com/jcg9129/cpforge.git
cd cpforge
cargo build --release --locked --bin cpf
./target/release/cpf --version
```

This prints the same version shown above when you build the matching code.
Copy `target/release/cpf` to a directory on your PATH. The default build
includes `cpf ui`. The CLI has no shell-completion command at present.
Use `cpf --help` or a subcommand's `--help` to see its flags.

Next, [create a workspace](quick-start.md).
