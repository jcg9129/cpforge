# Install cpf

Download your OS and CPU's `.tar.gz` archive and matching `.tar.gz.sha256`
from the [releases page](https://github.com/jcg9129/cpforge/releases), then
verify and install them:

```sh
sha256sum -c cpf-v0.10.0-x86_64-unknown-linux-gnu.tar.gz.sha256
tar -xzf cpf-v0.10.0-x86_64-unknown-linux-gnu.tar.gz
mkdir -p "$HOME/.local/bin"
cp cpf-v0.10.0-x86_64-unknown-linux-gnu/cpf "$HOME/.local/bin/"
export PATH="$HOME/.local/bin:$PATH"
cpf --version
```

![cpf prints its version](images/generated/version.svg)

These commands use version `v0.10.0` on x86-64 Linux as an example. Run them
in the download directory and change both file names to your release.
If no release is published, build from source below.

On macOS use `shasum -a 256 -c` in place of `sha256sum -c`. Choose
`aarch64-apple-darwin` for Apple silicon or `x86_64-apple-darwin` for Intel.
Linux also has an `aarch64-unknown-linux-gnu` archive. A matching checksum
checks the downloaded bytes; stop if verification fails. Extract only after
it passes. Add the PATH line to your shell startup file to keep it.
The archives include licenses and third-party notices.

Any directory on your `PATH` works; `~/.local/bin` is only the example.
Many Linux distributions add `~/.local/bin` (and `~/bin`) to `PATH` when it
exists. macOS adds neither: its `PATH` comes from `/etc/paths` and
`/etc/paths.d`, so either add the line to `~/.zprofile` (zsh is the default
shell):

```sh
echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.zprofile
```

or install into `/usr/local/bin`, which is already on `PATH`:

```sh
sudo mkdir -p /usr/local/bin
sudo install -m 755 cpf-v0.10.0-aarch64-apple-darwin/cpf /usr/local/bin/cpf
```

If macOS refuses to open a `cpf` downloaded with a browser ("cannot be
verified"), remove the quarantine flag after the checksum passed:
`xattr -d com.apple.quarantine <path-to>/cpf`. Archives downloaded with `curl`
or `gh release download` are not quarantined.

You also need `g++` for the built-in C++ profile, which uses
`-std=gnu++23`. See the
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

Copy `target/release/cpf` to a directory on your PATH. The default build
includes `cpf ui`.
Use `cpf --help` or a subcommand's `--help` to see its flags.

## Shell completions

`cpf completions <bash|zsh|fish>` prints a registration script for commands,
flags and workspace names. See [Shell completions in the command guide](https://github.com/jcg9129/cpforge/blob/main/docs/commands.md#shell-completions)
for installation in each shell. Completion reads local records without locks,
writes or network requests.

Next, [create a workspace](quick-start.md).
