"""Rebuild POJ synthetic HTML, written from the task's marker description only."""
from pathlib import Path
from boj_fixtures import toml

ROOT = Path(__file__).resolve().parent.parent / 'tests/fixtures/sites/poj'
URL = 'http://poj.org/problem?id=1000'
PAIR = [('1 2\n', '3\n')]


def page(extra='', samples=None, time='1000MS', memory='10000K', prose='Add the two values.'):
    if samples is None:
        samples = '<p class=pst>Sample Input</p><pre class=sio>1 2\n</pre><p class=pst>Sample Output</p><pre class=sio>3\n</pre>'
    return ('<!doctype html><meta charset=utf-8><title>1000 -- unused</title>'
            '<div class=ptt>Sum Paths</div><div class=plm><table><tr>'
            f'<td><b>Time Limit:</b> {time}</td><td><b>Memory Limit:</b> {memory}</td>'
            '<td>Submissions: 17</td><td>Accepted: 9</td>' + extra + '</tr></table></div>'
            '<p class=pst>Description</p><div class=ptx>' + prose + '</div>'
            '<p class=pst>Input</p><div class=ptx>Two integers.</div>'
            '<p class=pst>Output</p><div class=ptx>Their sum.</div>' + samples)


def case(name, raw=None, *, pairs=None, warnings=None, time_ms=1000, memory_bytes=10240000,
         failure=None, reason='', url=URL, wire=True, exchanges=None):
    directory = ROOT / name
    directory.mkdir(parents=True, exist_ok=True)
    if failure:
        expect = {'failure': failure, 'reason': reason}
    else:
        pairs = PAIR if pairs is None else pairs
        assert len(set(pairs)) == len(pairs)
        expect = {'identity': 'poj:1000', 'url': URL, 'title': 'Sum Paths', 'kind': 'batch',
                  'limits': {k: v for k, v in [('time_ms', time_ms), ('memory_bytes', memory_bytes)] if v is not None},
                  'availability': {'title': True, 'kind': True, 'time_ms': time_ms is not None, 'memory_bytes': memory_bytes is not None},
                  'warnings': warnings or [], 'samples': [{'input': a, 'answer': b} for a, b in pairs]}
    record = f'adapter = "poj"\ninput = {toml(url)}\nselection = "problem"\nexpect = {toml(expect)}\n'
    if wire:
        exchanges = exchanges if exchanges is not None else [(URL, 200, [], page() if raw is None else raw)]
        for i, (request, status, headers, body) in enumerate(exchanges):
            filename = f'body-{i}.html'
            (directory / filename).write_bytes(body.encode('utf-8'))
            exchange = {'url': request, 'conditional': False, 'status': status,
                        'headers': [['Content-Type', 'text/html; charset=utf-8']] + headers,
                        'body': filename, 'body_encoding': 'identity'}
            record += '\n[[exchange]]\n' + ''.join(f'{key} = {toml(value)}\n' for key, value in exchange.items())
    (directory / 'case.toml').write_text(record, encoding='utf-8', newline='\n')


def main():
    case('ordinary')
    case('case-time-limit', page('<td><b>Case Time Limit:</b> 2000mS</td>'), time_ms=2000)
    case('special-judge', page('<td><font color=red>Special Judge</font></td>'), warnings=['multiple_answers_hint'])
    case('two-numbered-pairs', page(samples=''.join(f'<p class=pst>Sample Input {i}</p><pre class=sio>{a}</pre><p class=pst>Sample Output {i}</p><pre class=sio>{b}</pre>' for i, (a, b) in enumerate([('7\n', '49\n'), ('8\n', '64\n')], 1))), pairs=[('7\n', '49\n'), ('8\n', '64\n')])
    case('missing-output', page(samples='<p class=pst>Sample Input</p><pre class=sio>1\n</pre>'), pairs=[], warnings=['samples_unparsed', 'no_samples'])
    case('missing-pre', page(samples='<p class=pst>Sample Input</p><div class=ptx>1</div><p class=pst>Sample Output</p><pre class=sio>3</pre>'), pairs=[], warnings=['samples_unparsed', 'no_samples'])
    case('output-first', page(samples='<p class=pst>Sample Output</p><pre class=sio>3</pre>'), pairs=[], warnings=['samples_unparsed', 'no_samples'])
    case('no-samples', page(samples=''), pairs=[], warnings=['no_samples'])
    raw = page()
    import re
    raw = re.sub(r'</?([a-z]+)', lambda m: m[0].upper(), raw)
    case('unquoted-uppercase', raw)
    case('canonical-bytes', page(samples='<p class=pst>Sample Input</p><pre class=sio> 7&amp;8<br>9&lt;10\n</pre><p class=pst>Sample Output</p><pre class=sio>answer</pre>'), pairs=[(' 7&8\n9<10\n', 'answer\n')])
    case('unknown-marker', '<body>Can not find problem</body>', failure='not_found')
    case('no-markers', '<body>Archive unavailable</body>', failure='unrecognized', reason='markers')
    case('www-input', url='https://www.poj.org/problem?ignored=1&id=1000#samples')
    case('parameter-order', url='http://poj.org/problem?x=1&id=1000&y=2')
    for name, path, reason in [('cid-contest', '/problem?id=1000&cid=1', 'contest_no_parser'), ('contest', '/showcontest?contest_id=1', 'contest_no_parser'), ('missing-id', '/problem', 'url'), ('duplicate-id', '/problem?id=1000&id=1000', 'url'), ('other-path', '/problem/', 'url'), ('invalid-id', '/problem?id=0999', 'url')]:
        case(name, url='http://poj.org' + path, wire=False, failure='unsupported', reason=reason)
    https = URL.replace('http:', 'https:')
    case('upgrade-redirect', exchanges=[(URL, 302, [['Location', https]], ''), (https, 200, [], page())])
    case('offsite-redirect', exchanges=[(URL, 302, [['Location', 'http://other.host/problem?id=1000']], '')], failure='network', reason='redirect_offsite')
    case('downgrade-after-upgrade', exchanges=[(URL, 302, [['Location', https]], ''), (https, 302, [['Location', URL]], '')], failure='network', reason='redirect_offsite')
    for path in ['/login', '/loginlog']:
        case(path[1:] + '-redirect', exchanges=[(URL, 302, [['Location', path]], '')], failure='auth_required')
    for name, kwargs, field in [('bad-time', {'time': '1 second'}, 'time_ms'), ('bad-memory', {'memory': '10MB'}, 'memory_bytes'), ('unicode-limit', {'time': '❄'}, 'time_ms')]:
        case(name, page(**kwargs), **{field: None}, warnings=[f'limits_unparsed{{{field}}}'])
    case('bad-case-limit', page('<td>Case Time Limit: unknown</td>'), time_ms=None, warnings=['limits_unparsed{time_ms}'])
    case('duplicate-time', page('<td>Time Limit: 2000MS</td>'), time_ms=None, warnings=['limits_unparsed{time_ms}'])
    case('multiple-answers', page(prose='Print any valid solution.'), warnings=['multiple_answers_hint'])
    case('tolerance-hint', page(prose='The absolute error must be small.'), warnings=['tolerance_hint'])
    case('hint-section', page() + '<p class=pst>Hint</p><div class=ptx>Print any valid answer.</div>', warnings=['multiple_answers_hint'])
    case('source-ignored', page() + '<p class=pst>Source</p><div class=ptx>Print any valid answer.</div>')
    case('special-and-prose', page('<td>Special Judge</td>', prose='Print any valid answer.'), warnings=['multiple_answers_hint'])
    for name, kwargs, field in [('overflow-time', {'time': '999999999999999999999MS'}, 'time_ms'),
                                ('overflow-memory', {'memory': '9223372036854775807K'}, 'memory_bytes'),
                                ('zero-time', {'time': '0MS'}, 'time_ms'), ('zero-memory', {'memory': '0K'}, 'memory_bytes')]:
        case(name, page(**kwargs), **{field: None}, warnings=[f'limits_unparsed{{{field}}}'])
    case('duplicate-case-time', page('<td>Case Time Limit: 2000MS</td><td>Case Time Limit: 3000MS</td>'), time_ms=None, warnings=['limits_unparsed{time_ms}'])
    case('lowercase-memory-unit', page(memory='10000k'), memory_bytes=None, warnings=['limits_unparsed{memory_bytes}'])
    case('duplicate-memory', page('<td>Memory Limit: 100K</td>'), memory_bytes=None, warnings=['limits_unparsed{memory_bytes}'])
    case('uppercase-class-refused', page().replace('class=ptt', 'class=PTT'), failure='unrecognized', reason='markers')
    case('duplicate-title', page() + '<div class=ptt>Other</div>', failure='unrecognized', reason='markers')
    case('duplicate-limits', page() + '<div class=plm></div>', failure='unrecognized', reason='markers')
    case('missing-title', page().replace('class=ptt', 'class=other'), failure='unrecognized', reason='markers')
    case('missing-limits', page().replace('class=plm', 'class=other'), failure='unrecognized', reason='markers')
    many = ''.join(f'<p class=pst>Sample Input {i}</p><pre class=sio>{i}</pre><p class=pst>Sample Output {i}</p><pre class=sio>{i*i}</pre>' for i in range(1, 66))
    case('samples-65', page(samples=many), failure='parser_failure', reason='too_many_samples')
    case('interactive-word-stays-batch', page(prose='This is an interactive problem.'))


if __name__ == '__main__':
    main()
