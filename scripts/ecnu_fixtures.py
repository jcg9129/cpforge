"""Synthetic EOJ pages, written from the task description without real HTML."""
from pathlib import Path
from boj_fixtures import toml

ROOT = Path(__file__).resolve().parents[1] / 'tests/fixtures/sites/ecnu'
URL = 'https://acm.ecnu.edu.cn/problem/1/'
PAIR = [('1 2\n', '3\n')]


def example(input='1 2', output='3'):
    return ('<div class=example><div class=input><pre class=sample-content>' + input +
            '</pre></div><div class=output><pre class=sample-content>' + output + '</pre></div></div>')


def page(*, title='1. Synthetic sum', time='2.0 sec', memory='256 MB',
         samples=None, prose='计算 $a+b$。', tags='', extra=''):
    # Deliberately no doctype, matching the site. Other h1 classes do not count.
    return ('<meta charset=utf-8><title>Unused title</title><h1 class=ui>Logo</h1>'
            '<h1 class="header ui">' + title + '</h1><div class=problem-header>'
            '<p><strong>单点时限:</strong> ' + time + '</p>'
            '<p><strong>内存限制:</strong> ' + memory + '</p>' + extra + '</div>'
            '<div id=problem-tag>' + tags + '</div><div class=problem-body><p>' + prose + '</p>' +
            (example() if samples is None else samples) + '</div>')


def case(name, raw=None, *, pairs=None, warnings=None, time_ms=2000, memory_bytes=268435456,
         title='Synthetic sum', kind='batch', failure=None, reason='', url=URL,
         number='1', wire=True, exchanges=None):
    directory = ROOT / name
    directory.mkdir(parents=True, exist_ok=True)
    canonical = f'https://acm.ecnu.edu.cn/problem/{number}/'
    if failure:
        expect = {'failure': failure, 'reason': reason}
    else:
        pairs = PAIR if pairs is None else pairs
        assert len(set(pairs)) == len(pairs)
        expect = {'identity': 'ecnu:' + number, 'url': canonical, 'kind': kind,
                  'limits': {k: v for k, v in [('time_ms', time_ms), ('memory_bytes', memory_bytes)] if v is not None},
                  'availability': {'title': title is not None, 'kind': True, 'time_ms': time_ms is not None, 'memory_bytes': memory_bytes is not None},
                  'warnings': warnings or [], 'samples': [{'input': a, 'answer': b} for a, b in pairs]}
        if title is not None:
            expect['title'] = title
    record = f'adapter = "ecnu"\ninput = {toml(url)}\nselection = "problem"\nexpect = {toml(expect)}\n'
    if wire:
        exchanges = exchanges if exchanges is not None else [(canonical, 200, [], page() if raw is None else raw)]
        for i, (request, status, headers, body) in enumerate(exchanges):
            filename = f'body-{i}.html'
            (directory / filename).write_text(body, encoding='utf-8', newline='\n')
            exchange = {'url': request, 'conditional': False, 'status': status,
                        'headers': [['Content-Type', 'text/html; charset=utf-8']] + headers,
                        'body': filename, 'body_encoding': 'identity'}
            record += '\n[[exchange]]\n' + ''.join(f'{key} = {toml(value)}\n' for key, value in exchange.items())
    (directory / 'case.toml').write_text(record, encoding='utf-8', newline='\n')


def main():
    case('ordinary')
    case('two-samples', page(samples=example() + example('5 8', '13')), pairs=PAIR + [('5 8\n', '13\n')])
    case('description-only', page(samples=''), pairs=[], warnings=['no_samples'])
    case('statement-limits-ignored', page(prose='<strong>单点时限:</strong> 99 sec <strong>内存限制:</strong> 1 MB'))
    case('other-tags', page(tags='<a class="ui label">math</a><label>noninteractive</label>'))
    for tag in ['<a class="ui label"> interactive </a>', '<label>interactive</label>', '<span class=label>interactive</span>']:
        name = 'interactive-' + ('link' if tag.startswith('<a') else 'label' if tag.startswith('<label') else 'span')
        case(name, page(tags=tag, samples='<div class=example>malformed but skipped</div>'),
             kind='interactive', pairs=[], warnings=['interactive_samples_skipped'])
    case('interactive-prose-ignored', page(prose='An interactive story.'), warnings=[])
    case('entities', page(samples=example('&lt;&amp;&gt; &nbsp; 中文', '&quot;ok&quot;')), pairs=[('<&>   中文\n', '"ok"\n')])
    case('leading-newline', page(samples=example('\n1\n2', '\n3\n')), pairs=[('1\n2\n', '3\n')])
    case('canonical-bytes', page(samples=example(' \t1\r\n2\r3<br>4\n\n', ' 10\t')), pairs=[(' \t1\n2\n3\n4\n\n', ' 10\t\n')])
    case('empty-sides', page(samples=example('', '')), pairs=[('', '')])
    case('outside-example-ignored', page() + example('999', '1000'))
    case('tolerance-hint', page(prose='The absolute error must be small.'), warnings=['tolerance_hint'])
    case('multiple-answer-hint', page(prose='Print any valid solution.'), warnings=['multiple_answers_hint'])
    case('empty-title', page(title='1. '), title=None, warnings=['title_unparsed'])
    case('long-title', page(title='1. ' + 'x'*1025), title=None, warnings=['title_unparsed'])
    case('title-1024', page(title='1. ' + 'x'*1024), title='x'*1024)
    case('collapsed-title', page(title='1.  Synthetic\n sum '))
    for name, raw in [
        ('title-number-mismatch', page(title='2. Synthetic sum')),
        ('title-prefix-missing', page(title='Synthetic sum')),
        ('title-class-missing', page().replace('class="header ui"', 'class=header')),
        ('duplicate-title', page() + '<h1 class="ui header">1. Extra</h1>'),
        ('missing-header', page().replace('class=problem-header', 'class=other')),
        ('duplicate-header', page() + '<div class=problem-header></div>'),
        ('missing-body', page().replace('class=problem-body', 'class=other')),
        ('duplicate-body', page() + '<div class=problem-body></div>'),
        ('duplicate-time', page(extra='<p><strong>单点时限:</strong> 1 sec</p>')),
        ('duplicate-memory', page(extra='<p><strong>内存限制:</strong> 1 MB</p>')),
    ]:
        case(name, raw, failure='unrecognized', reason='markers')
    case('missing-time-label', page().replace('单点时限:', 'Other:'), time_ms=None, warnings=['limits_unparsed{time_ms}'])
    case('missing-memory-label', page().replace('内存限制:', 'Other:'), memory_bytes=None, warnings=['limits_unparsed{memory_bytes}'])
    case('fast-time', page(time='0.025 sec'), time_ms=25)
    case('whole-ms-trailing-zero', page(time='1.2340 sec'), time_ms=1234)
    for name, value in [('bad-time', '2 seconds'), ('zero-time', '0 sec'), ('fractional-ms', '0.0005 sec'),
                        ('overflow-time', '9223372036854775807 sec'), ('time-empty-fraction', '1. sec')]:
        case(name, page(time=value), time_ms=None, warnings=['limits_unparsed{time_ms}'])
    for name, value in [('bad-memory', '256 MiB'), ('decimal-memory', '1.5 MB'), ('zero-memory', '0 MB'), ('overflow-memory', '9223372036854775807 MB')]:
        case(name, page(memory=value), memory_bytes=None, warnings=['limits_unparsed{memory_bytes}'])
    for name, raw in [
        ('missing-input', example().replace('class=input', 'class=other')),
        ('missing-output', example().replace('class=output', 'class=other')),
        ('missing-pre', example().replace('class=sample-content', 'class=other')),
        ('duplicate-input', example().replace('<div class=output>', '<div class=input></div><div class=output>')),
        ('duplicate-output', example().replace('<div class=output>', '<div class=output></div><div class=output>')),
        ('duplicate-pre', example().replace('</pre>', '</pre><pre class=sample-content>extra</pre>', 1)),
    ]:
        case(name, page(samples=raw), failure='parser_failure', reason='pairing')
    for count in [64, 65]:
        raw = page(samples=''.join(example(str(i), str(i+1)) for i in range(count)))
        if count == 64:
            case('samples-64', raw, pairs=[(f'{i}\n', f'{i+1}\n') for i in range(count)])
        else:
            case('samples-65', raw, failure='parser_failure', reason='too_many_samples')
    case('input-no-slash', url=URL.rstrip('/'))
    case('http-input', url='http://acm.ecnu.edu.cn/problem/1')
    case('ignored-query', url=URL + '?unused=yes#samples')
    case('maximum-id', page(title='999999. Synthetic sum'), number='999999', url='https://acm.ecnu.edu.cn/problem/999999/')
    for name, path, reason in [('list', '/problem/list/', 'url'), ('slug', '/problem/sum/', 'url'),
                               ('index', '/problem/', 'url'), ('zero', '/problem/0/', 'url'),
                               ('leading-zero', '/problem/01/', 'url'), ('too-long-id', '/problem/1000000/', 'url'),
                               ('double-slash', '/problem/1//', 'url'), ('submit-path', '/problem/1/submit/', 'url'),
                               ('root', '/', 'url'), ('contest', '/contest/123/', 'contest_no_parser'),
                               ('contest-task', '/contest/123/problem/A/', 'contest_no_parser')]:
        case(name, url='https://acm.ecnu.edu.cn' + path, wire=False, failure='unsupported', reason=reason)
    case('http-404', exchanges=[(URL, 404, [], 'Oops! Page Not Found...')], failure='not_found')
    case('challenge', '<div id=challenge-running></div>', failure='challenge')
    for name, target, failure, reason in [('login-redirect', '/login/?next=/problem/1/', 'auth_required', ''),
                                           ('other-problem-redirect', '/problem/2/', 'unrecognized', 'redirect'),
                                           ('offsite-redirect', 'https://other.invalid/problem/1/', 'network', 'redirect_offsite')]:
        case(name, exchanges=[(URL, 302, [['Location', target]], '')], failure=failure, reason=reason)
    final = URL.rstrip('/')
    case('same-problem-redirect', exchanges=[(URL, 302, [['Location', final]], ''), (final, 200, [], page())])


if __name__ == '__main__':
    main()
