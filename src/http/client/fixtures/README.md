The loopback fixtures are a dedicated CA, a CA-signed `cpf.test` leaf, and its
public test-only PKCS#8 key. Its SANs also cover `atcoder.jp`, `cses.fi`,
`codeforces.com`, `open.kattis.com`, `yukicoder.me`, `dmoj.ca`, `acm.timus.ru`, `poj.org` (HTTP upgrade tests), `www.hackerearth.com`, `www.hackerrank.com`, `algotester.com`, `infoarena.ro`, `www.dotcpp.com`, `koistudy.net`, `acm.ecnu.edu.cn`, `aceptaelreto.com`, `jutge.org`, `laptrinhonline.club`, `mcpt.ca`, `coder.husc.edu.vn`, `acmp.ru`, `projecteuler.net`, `oj.ntucpc.org`, `acm.cs.nthu.edu.tw`, `qoj.ac`, `contest.ucup.ac`, `uoj.ac`, `usaco.org`, `www.luogu.com.cn`, `quera.org`, `szkopul.edu.pl`, `acmicpc.net`, `www.spoj.com`, `train.nzoi.org.nz`, `toph.co`, `matcomgrader.com`, `informatics.msk.ru`, `eolymp.com`, `eolympusercontent.com`, `oj.uz`, `static.oj.uz`, `api.loj.ac`, `judgeapi.u-aizu.ac.jp`, `judgedat.u-aizu.ac.jp`,
`v3.api.judge.yosupo.jp` and `storage.googleapis.com` for loopback tests.
Never install this CA in an OS trust store.

Renew all three DER files with `python3 -B tests/http_tls_fixtures.py` from the
repository root. This requires Python 3 and OpenSSL 1.1.1 or later, creates fresh
RSA-2048 keys, signs with SHA-256, and removes all scratch files and the CA key.
Run `python3 -B tests/http_tls_fixtures.py --check` to verify the checked-in chain,
server purpose, hostname, validity, and key match without renewing it. Renew
before the leaf's expiry (printed by the script); its lifetime is 397 days.

The old leaf had a roughly 100-year lifetime. Extra trust anchors do not bypass
OS TLS certificate policy. The replacement keeps a DNS SAN, serverAuth EKU,
critical key usage and basic constraints, and a lifetime below both 825 days and
398 days. It is a leaf signed by a separate CA, never a self-signed server cert.

In the pinned rustls-platform-verifier 0.7.1, `BuilderVerifierExt` only offers
`with_platform_verifier()` for system trust. `Verifier::new_with_extra_roots`
supports Linux, macOS and Windows. The macOS implementation sets SecTrust anchor
certificates and retains system anchors; Windows retries an untrusted/partial
chain with a CryptoAPI engine whose exclusive root store holds the extra roots.
See the exact [Apple implementation][apple] and [Windows implementation][windows].
The `http-test-hooks` client uses that API only when given test roots, with the
production TLS settings. With no test roots it uses the production verifier.
No alternate verifier, disabled certificate checks, or OS trust changes are used.

The platform policy regression test reports certificate verification failures
directly. The loopback tests cover the local portions of sites SI-1.02, SI-1.04
and SI-1.05, plus the absence of redirects, connection reuse and hidden replay
required by §2.2. Negative handshakes assert zero HTTP bytes: in TLS 1.3 the
server may finish its handshake before receiving the client's rejection alert.

[apple]: https://docs.rs/crate/rustls-platform-verifier/0.7.1/source/src/verification/apple.rs
[windows]: https://docs.rs/crate/rustls-platform-verifier/0.7.1/source/src/verification/windows.rs
