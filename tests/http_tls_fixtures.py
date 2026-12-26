"""Renew/check the public loopback TLS fixtures using Python 3 and OpenSSL 1.1.1+.

Run from any directory: python3 -B tests/http_tls_fixtures.py [--check].
Only the three DER fixtures persist; CA keys and intermediate files are removed.
Renewal creates fresh random keys and dates, preserving the certificate profile.
"""

import argparse
import datetime
from pathlib import Path
import subprocess
import tempfile


REPO = Path(__file__).resolve().parent.parent
FIXTURES = REPO / "src" / "http" / "client" / "fixtures"
PROFILE = """
[req]
distinguished_name = dn
[dn]
[root]
basicConstraints = critical,CA:TRUE,pathlen:0
keyUsage = critical,keyCertSign,cRLSign
subjectKeyIdentifier = hash
authorityKeyIdentifier = keyid:always
[server]
basicConstraints = critical,CA:FALSE
keyUsage = critical,digitalSignature,keyEncipherment
extendedKeyUsage = serverAuth
subjectAltName = DNS:cpf.test,DNS:cses.fi,DNS:atcoder.jp,DNS:codeforces.com,DNS:open.kattis.com,DNS:yukicoder.me,DNS:dmoj.ca,DNS:acm.timus.ru,DNS:poj.org,DNS:www.hackerearth.com,DNS:www.hackerrank.com,DNS:algotester.com,DNS:infoarena.ro,DNS:www.dotcpp.com,DNS:koistudy.net,DNS:acm.ecnu.edu.cn,DNS:aceptaelreto.com,DNS:jutge.org,DNS:laptrinhonline.club,DNS:mcpt.ca,DNS:coder.husc.edu.vn,DNS:acmp.ru,DNS:projecteuler.net,DNS:qoj.ac,DNS:contest.ucup.ac,DNS:uoj.ac,DNS:usaco.org,DNS:www.luogu.com.cn,DNS:quera.org,DNS:szkopul.edu.pl,DNS:acmicpc.net,DNS:www.spoj.com,DNS:tioj.ck.tp.edu.tw,DNS:oj.ntucpc.org,DNS:acm.cs.nthu.edu.tw,DNS:train.nzoi.org.nz,DNS:toph.co,DNS:matcomgrader.com,DNS:www.codechef.com,DNS:zerojudge.tw,DNS:informatics.msk.ru,DNS:oj.uz,DNS:static.oj.uz,DNS:eolymp.com,DNS:eolympusercontent.com,DNS:api.loj.ac,DNS:judgeapi.u-aizu.ac.jp,DNS:judgedat.u-aizu.ac.jp,DNS:v3.api.judge.yosupo.jp,DNS:storage.googleapis.com
subjectKeyIdentifier = hash
authorityKeyIdentifier = keyid:always
"""


def openssl(work, *args, data=None, check=True):
    result = subprocess.run(
        ["openssl", *map(str, args)], cwd=work, input=data,
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False, timeout=30,
    )
    if check and result.returncode:
        raise RuntimeError(result.stderr.decode(errors="replace"))
    return result


def renew(work):
    (work / "profile.cnf").write_text(PROFILE, encoding="utf-8")
    for name in ("root", "server"):
        openssl(work, "genpkey", "-algorithm", "RSA", "-pkeyopt",
                "rsa_keygen_bits:2048", "-out", f"{name}-key.pem")
    openssl(work, "req", "-new", "-x509", "-sha256", "-days", "3650",
            "-key", "root-key.pem", "-subj", "/CN=cpforge local fixture CA",
            "-config", "profile.cnf", "-extensions", "root", "-out", "root.pem")
    openssl(work, "req", "-new", "-sha256", "-key", "server-key.pem",
            "-subj", "/CN=cpf.test", "-config", "profile.cnf", "-out", "server.csr")
    # Stay below both the 825-day and 398-day macOS TLS leaf limits. A custom
    # anchor does not exempt the leaf from the platform's certificate policy.
    openssl(work, "x509", "-req", "-sha256", "-days", "397", "-in", "server.csr",
            "-CA", "root.pem", "-CAkey", "root-key.pem", "-set_serial", "2",
            "-extfile", "profile.cnf", "-extensions", "server", "-out", "server.pem")
    result = {}
    for name in ("root", "server"):
        result[f"{name}.der"] = openssl(
            work, "x509", "-in", f"{name}.pem", "-outform", "DER",
        ).stdout
    result["server-key.der"] = openssl(
        work, "pkcs8", "-topk8", "-nocrypt", "-in", "server-key.pem", "-outform", "DER",
    ).stdout
    return result


def verify(work, fixtures):
    for name in ("root", "server"):
        (work / f"{name}.pem").write_bytes(openssl(
            work, "x509", "-inform", "DER", "-outform", "PEM", data=fixtures[f"{name}.der"],
        ).stdout)
        details = openssl(work, "x509", "-in", f"{name}.pem", "-noout", "-text").stdout
        assert b"Public-Key: (2048 bit)" in details, f"{name}: require RSA-2048"
        assert b"Signature Algorithm: sha256WithRSAEncryption" in details, name
        if name == "root":
            assert b"CA:TRUE, pathlen:0" in details
            assert b"Certificate Sign, CRL Sign" in details
        else:
            assert b"CA:FALSE" in details
            assert b"TLS Web Server Authentication" in details
            assert b"DNS:cpf.test" in details
    dates = openssl(work, "x509", "-in", "server.pem", "-noout", "-dates").stdout
    start, end = [
        datetime.datetime.strptime(line.split("=", 1)[1], "%b %d %H:%M:%S %Y GMT")
        .replace(tzinfo=datetime.timezone.utc)
        for line in dates.decode("ascii").splitlines()
    ]
    assert datetime.timedelta(0) < end - start <= datetime.timedelta(days=397)
    assert start <= datetime.datetime.now(datetime.timezone.utc) < end, "renew expired fixture"
    args = ("verify", "-CAfile", "root.pem", "-no-CApath", "-x509_strict",
            "-purpose", "sslserver")
    openssl(work, *args, "-verify_hostname", "cpf.test", "server.pem")
    for host in ("cses.fi", "atcoder.jp", "codeforces.com", "open.kattis.com", "yukicoder.me", "dmoj.ca", "acm.timus.ru", "poj.org", "www.hackerearth.com", "www.hackerrank.com", "algotester.com", "infoarena.ro", "www.dotcpp.com", "koistudy.net", "acm.ecnu.edu.cn", "aceptaelreto.com", "jutge.org", "laptrinhonline.club", "mcpt.ca", "coder.husc.edu.vn", "acmp.ru", "projecteuler.net", "qoj.ac", "contest.ucup.ac", "uoj.ac", "usaco.org", "www.luogu.com.cn", "quera.org", "szkopul.edu.pl", "acmicpc.net", "www.spoj.com", "tioj.ck.tp.edu.tw", "oj.ntucpc.org", "acm.cs.nthu.edu.tw", "train.nzoi.org.nz", "toph.co", "matcomgrader.com", "www.codechef.com", "zerojudge.tw", "informatics.msk.ru", "eolymp.com", "eolympusercontent.com", "oj.uz", "static.oj.uz", "api.loj.ac", "judgeapi.u-aizu.ac.jp", "judgedat.u-aizu.ac.jp", "v3.api.judge.yosupo.jp", "storage.googleapis.com"):
        openssl(work, *args, "-verify_hostname", host, "server.pem")
    assert openssl(work, *args, "-verify_hostname", "other.test", "server.pem",
                   check=False).returncode, "wrong hostname accepted"
    assert openssl(work, *args, "-attime", str(int(end.timestamp()) + 1), "server.pem",
                   check=False).returncode, "expired leaf accepted"
    cert_key = openssl(work, "x509", "-in", "server.pem", "-noout", "-pubkey").stdout
    cert_key = openssl(work, "pkey", "-pubin", "-outform", "DER", data=cert_key).stdout
    actual_key = openssl(work, "pkey", "-inform", "DER", "-pubout", "-outform", "DER",
                         data=fixtures["server-key.der"]).stdout
    assert cert_key == actual_key, "server key does not match the leaf"
    print(f"TLS fixtures: strict server chain, hostname, expiry and key checks pass; expires {end.date()}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="verify without renewing")
    args = parser.parse_args()
    # Keep all scratch files inside the worktree, including on renewal failure.
    with tempfile.TemporaryDirectory(prefix=".http-certificates-", dir=REPO) as scratch:
        work = Path(scratch)
        fixtures = (
            {name: (FIXTURES / name).read_bytes()
             for name in ("root.der", "server.der", "server-key.der")}
            if args.check else renew(work)
        )
        verify(work, fixtures)
        if not args.check:
            for name, data in fixtures.items():
                (FIXTURES / name).write_bytes(data)


if __name__ == "__main__":
    main()
