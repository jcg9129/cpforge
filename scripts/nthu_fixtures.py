"""Build invented NTHUOJ pages from the contract, without network access."""
from pathlib import Path
from boj_fixtures import toml

ROOT = Path(__file__).resolve().parent.parent / 'tests/fixtures/sites/nthu'
HOST = 'https://acm.cs.nthu.edu.tw'
URL = HOST + '/problem/1001/'
TITLE = 'Synthetic Totals'
PAIR = [('30 70\n', '100\n')]


def page(*, title='1001 - Synthetic Totals', rows=None, samples=('30 70\n', '100\n'),
         prose='Add the two integers.', extra='', modal=True):
    if rows is None:
        rows = [('1.5 sec', '64 MB')]
    limits = ('<div id="limit_1001" hidden><table><thead><tr><th>Case</th>'
              '<th>Time Limit</th><th>Memory Limit</th></tr></thead><tbody>'
              + ''.join(f'<tr><td>Case {i}</td><td>{t}</td><td>{m}</td></tr>'
                        for i, (t, m) in enumerate(rows, 1)) + '</tbody></table></div>') if modal else ''
    return ('<!doctype html><meta charset=utf-8><title>unrelated browser title</title>'
            '<div class="pname"><h2>' + title + '</h2></div>' + limits
            + '<main><h3>Description</h3><div>' + prose + '</div>'
            '<h3>Input</h3><p>Two integers.</p><h3>Output</h3><p>The sum.</p>'
            '<h3>Sample Input</h3><textarea id="1001_sampleIn">' + samples[0] + '</textarea>'
            '<h3>Sample Output</h3><textarea id="1001_sampleOut">' + samples[1] + '</textarea>'
            + extra + '<h3>Tags</h3><p>arithmetic</p></main>')


def case(name, raw=None, *, failure=None, reason='', warnings=None, pairs=None,
         time_ms=1500, memory_bytes=64 << 20, title=TITLE, url=URL, wire=True,
         status=200, headers=None):
    directory = ROOT / name
    directory.mkdir(parents=True, exist_ok=True)
    if failure:
        expected = dict(failure=failure, reason=reason)
    else:
        pairs = PAIR if pairs is None else pairs
        assert len(set(pairs)) == len(pairs)
        expected = dict(identity='nthu:1001', url=URL, kind='batch',
                        limits={k: v for k, v in [('time_ms', time_ms), ('memory_bytes', memory_bytes)] if v is not None},
                        availability=dict(title=title is not None, kind=True, time_ms=time_ms is not None,
                                          memory_bytes=memory_bytes is not None),
                        warnings=warnings or [], samples=[dict(input=a, answer=b) for a, b in pairs])
        if title is not None:
            expected['title'] = title
    record = f'adapter = "nthu"\ninput = {toml(url)}\nselection = "problem"\nexpect = {toml(expected)}\n'
    if wire:
        filename = 'body-0.html'
        (directory / filename).write_text(page() if raw is None else raw, encoding='utf-8', newline='')
        exchange = dict(url=URL, conditional=False, status=status,
                        headers=[['Content-Type', 'text/html; charset=utf-8']] + (headers or []),
                        body=filename, body_encoding='identity')
        record += '\n[[exchange]]\n' + ''.join(f'{key} = {toml(value)}\n' for key, value in exchange.items())
    (directory / 'case.toml').write_text(record, encoding='utf-8', newline='\n')


def main():
    case('ordinary')
    case('nbsp-title', page(title='1001 - Synthetic  Totals&nbsp;&nbsp;'))
    case('unicode-title', page(title='1001 - 合計&nbsp;'), title='合計')
    case('title-number-mismatch', page(title='1002 - Another task'), failure='unrecognized', reason='markers')
    case('title-prefix-missing', page(title='Synthetic Totals'), failure='unrecognized', reason='markers')
    case('empty-title', page(title='1001 - &nbsp;&nbsp;'), title=None, warnings=['title_unparsed'])
    case('long-title', page(title='1001 - ' + 'x' * 1025), title=None, warnings=['title_unparsed'])
    case('title-byte-boundary', page(title='1001 - ' + 'é' * 512), title='é' * 512)
    case('title-over-byte-boundary', page(title='1001 - ' + 'é' * 513), title=None, warnings=['title_unparsed'])
    case('limit-maxima', page(rows=[('2 sec', '32 MB'), ('0.125 sec', '128 MB'), ('1 sec', '64 MB')]),
         time_ms=2000, memory_bytes=128 << 20)
    case('zero-limit-rows', page(rows=[]), time_ms=None, memory_bytes=None,
         warnings=['limits_unparsed{time_ms}', 'limits_unparsed{memory_bytes}'])
    case('malformed-cells', page(rows=[('1 s', '32MB')]), time_ms=None, memory_bytes=None,
         warnings=['limits_unparsed{time_ms}', 'limits_unparsed{memory_bytes}'])
    for name, value in [('bad-time', '1 s'), ('zero-time', '0 sec'), ('fractional-ms', '0.0001 sec'),
                        ('overflow-time', '999999999999999999999 sec'), ('trailing-dot', '1. sec')]:
        case(name, page(rows=[('2 sec', '64 MB'), (value, '32 MB')]), time_ms=None,
             warnings=['limits_unparsed{time_ms}'])
    for name, value in [('bad-memory', '32MB'), ('zero-memory', '0 MB'), ('fractional-memory', '1.5 MB'),
                        ('overflow-memory', '999999999999999999999 MB')]:
        case(name, page(rows=[('1.5 sec', '64 MB'), ('1 sec', value)]), memory_bytes=None,
             warnings=['limits_unparsed{memory_bytes}'])
    case('missing-modal', page(modal=False), failure='unrecognized', reason='markers')
    case('duplicate-modal', page() + '<div id=limit_1001></div>', failure='unrecognized', reason='markers')
    case('missing-title', page().replace('class="pname"', 'class="other"'), failure='unrecognized', reason='markers')
    case('duplicate-title', page() + '<div class=pname><h2>1001 - Other</h2></div>', failure='unrecognized', reason='markers')
    for kind in ['Code', 'Header']:
        # Missing samples establish that unsupported kind wins before sample parsing.
        extension = 'c' if kind == 'Code' else 'h'
        raw = page(extra=f'<h3>Partial Judge {kind}</h3><a href="/problem/partial/1001.{extension}/">Download</a>')
        case('partial-judge-' + kind.lower(), raw.replace('1001_sampleIn', 'absent'), failure='unsupported', reason='kind')
    case('canonical-bytes', page(samples=('\r\n 7&amp;8\r\n9&lt;10\r', '\n&lt;ok&gt;&#13;&#10;tail')),
         pairs=[(' 7&8\n9<10\n', '<ok>\ntail\n')])
    case('multiple-cases-one-pair', page(samples=('2\n3 4\n5 6', '7\n11')), pairs=[('2\n3 4\n5 6\n', '7\n11\n')])
    case('double-opening-newline', page(samples=('\n\n1', '\n2')), pairs=[('\n1\n', '2\n')])
    case('literal-markup', page(samples=('<br><b>x</b>', '<result>')), pairs=[('<br><b>x</b>\n', '<result>\n')])
    case('opening-newlines-only', page(samples=('\r\n', '\n')), pairs=[], warnings=['no_samples'])
    case('empty-textareas', page(samples=('', '')), pairs=[], warnings=['no_samples'])
    case('one-empty-input', page(samples=('', 'result')), failure='parser_failure', reason='pairing')
    case('one-empty-output', page(samples=('1', '')), failure='parser_failure', reason='pairing')
    case('missing-textarea', page().replace('1001_sampleOut', 'other'), failure='unrecognized', reason='markers')
    case('duplicate-textarea', page() + '<textarea id=1001_sampleIn>different</textarea>', failure='unrecognized', reason='markers')
    case('wrong-sample-tag', page().replace('textarea', 'pre'), failure='unrecognized', reason='markers')
    case('tolerance-hint', page(prose='The absolute error must be small.'), warnings=['tolerance_hint'])
    case('multiple-answers', page(prose='Print any valid solution.'), warnings=['multiple_answers_hint'])
    for section in ['Input', 'Output']:
        raw = page().replace(f'<h3>{section}</h3>', f'<h3>{section}</h3><p>Print any valid solution.</p>')
        case(section.lower() + '-hint', raw, warnings=['multiple_answers_hint'])
    case('direct-prose-hint', page().replace('<h3>Input</h3>', '<h3>Input</h3>Print any valid solution.'), warnings=['multiple_answers_hint'])
    case('tags-ignored', page().replace('arithmetic', 'absolute error; print any valid solution'))
    case('samples-hints-ignored', page(samples=('absolute error', 'print any valid solution')),
         pairs=[('absolute error\n', 'print any valid solution\n')])
    case('http-404', '<title>404</title><p>problem 1001 does not exist</p>', status=404, failure='not_found')
    case('login-redirect', '', status=302, headers=[['Location', '/users/login/?next=/problem/1001/']], failure='auth_required')
    case('identity-redirect', '', status=302, headers=[['Location', '/problem/1002/']], failure='unrecognized', reason='redirect')
    case('offsite-redirect', '', status=302, headers=[['Location', 'https://example.invalid/']], failure='network', reason='redirect_offsite')
    case('no-trailing-slash', url=HOST + '/problem/1001')
    case('http-normalized', url='http://ACM.CS.NTHU.EDU.TW/problem/1001/?ignored=1#sample')
    for name, path, reason in [('contest', '/contest/12/', 'contest_no_parser'),
                               ('contest-problem', '/contest/12/problem/1001/', 'contest_no_parser'),
                               ('partial-path', '/problem/partial/1001.c/', 'url'),
                               ('listing', '/problem/', 'url'), ('contest-listing', '/contest/', 'url'), ('other-path', '/users/submit/1001', 'url'),
                               ('double-slash', '/problem/1001//', 'url')]:
        case(name, url=HOST + path, wire=False, failure='unsupported', reason=reason)
    for n in ['', '0', '01', '1000000', '+1', '1a']:
        case('invalid-id-' + ('plus' if n == '+1' else n or 'empty'), url=HOST + f'/problem/{n}/', wire=False, failure='unsupported', reason='url')
    case('wrong-host', url='https://other.acm.cs.nthu.edu.tw/problem/1001/', wire=False, failure='unsupported', reason='url')


if __name__ == '__main__':
    main()
