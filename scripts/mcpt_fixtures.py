"""Synthetic MCPT error and identity edge cases; no real pages or network I/O."""
from pathlib import Path
from boj_fixtures import toml

ROOT = Path(__file__).resolve().parents[1] / 'tests/fixtures/sites/mcpt'
URL = 'https://mcpt.ca/problem/sum1'
PAGE = '''<!doctype html><html lang="en"><head><meta charset="utf-8"><title>Invented MCPT edge case</title>{metadata}</head><body>
<div id="content-left">
<div class="problem-title"><h2>Invented lantern count</h2></div>
<div class="content-description"><p>Count the lanterns on two shelves.</p>
<h4>Sample Input 1</h4><pre><code>4 9</code></pre>
<h4>Sample Output 1</h4><pre><code>13</code></pre></div>
<div id="comments"><div class="content content-description"><p>This is an interactive problem.</p>
<h4>Sample Input 1</h4><pre><code>8 8</code></pre>
<h4>Sample Output 1</h4><pre><code>999</code></pre></div></div>
</div>
<div class="problem-info-entry"><span class="pi-name">Time limit:</span><span class="pi-value">1.0s</span></div>
<div class="problem-info-entry"><span class="pi-name">Memory limit:</span><span class="pi-value">256M</span></div>
</body></html>
'''
SUCCESS = {
    'identity': 'mcpt:sum1', 'url': URL, 'title': 'Invented lantern count',
    'kind': 'batch', 'limits': {'time_ms': 1000, 'memory_bytes': 268435456},
    'availability': {'title': True, 'kind': True, 'time_ms': True, 'memory_bytes': True},
    'warnings': [], 'samples': [{'input': '4 9\n', 'answer': '13\n'}],
}


def case(name, *, url=URL, expected=SUCCESS, status=None, headers=None, body=None):
    directory = ROOT / name
    directory.mkdir(parents=True, exist_ok=True)
    record = (f'adapter = "mcpt"\ninput = {toml(url)}\nselection = "problem"\n'
              f'expect = {toml(expected)}\n')
    if status is not None:
        exchange = {'url': URL, 'conditional': False, 'status': status,
                    'headers': headers if headers is not None else [['Content-Type', 'text/html; charset=utf-8']],
                    'body': 'body-0.html', 'body_encoding': 'identity'}
        record += '\n[[exchange]]\n' + ''.join(f'{key} = {toml(value)}\n' for key, value in exchange.items())
        (directory / 'body-0.html').write_text(body, encoding='utf-8', newline='')
    (directory / 'case.toml').write_text(record, encoding='utf-8', newline='\n')


def main():
    case('comments', status=200, body=PAGE.format(metadata=''))
    case('empty-host-canonical', status=200, body=PAGE.format(metadata=
         '<link rel="canonical" href="https:///problem/sum1">'
         '<meta property="og:url" content="https:///problem/sum1">'))
    case('not-found', expected={'failure': 'not_found', 'reason': ''}, status=404,
         body='<!doctype html><meta charset="utf-8"><h2>No such problem</h2>\n')
    case('login-redirect', expected={'failure': 'auth_required', 'reason': ''}, status=302,
         headers=[['Location', '/accounts/login/?next=/problem/sum1']],
         body='<!doctype html><meta charset="utf-8"><p>Login redirect.</p>\n')
    for name, path in {
        'contest': '/contest/winter', 'contest-descendant': '/contest/winter/ranking/',
        'unsupported-contest-bare': '/contest', 'unsupported-long': '/problem/' + 'a' * 33,
        'unsupported-uppercase': '/problem/Sum1', 'unsupported-hyphen': '/problem/a-b',
        'unsupported-underscore': '/problem/a_b', 'unsupported-empty': '/problem/',
        'unsupported-submit': '/problem/sum1/submit', 'unsupported-pdf': '/problem/sum1/pdf',
        'unsupported-editorial': '/problem/sum1/editorial', 'unsupported-problems': '/problems',
        'unsupported-submissions': '/submissions', 'unsupported-user': '/user/test',
        'unsupported-api': '/api/v2/problems', 'unsupported-root': '/',
        'unsupported-double-slash': '//problem//sum1', 'unsupported-rank': '/problem/sum1/rank/',
    }.items():
        case(name, url='https://mcpt.ca' + path, expected={
            'failure': 'unsupported',
            'reason': 'contest_no_parser' if name.startswith('contest') else 'url',
        })
    for name, origin in [('unsupported-port', 'https://mcpt.ca:8443'),
                         ('unsupported-subdomain', 'https://other.mcpt.ca')]:
        case(name, url=origin + '/problem/sum1', expected={'failure': 'unsupported', 'reason': 'url'})


if __name__ == '__main__':
    main()
