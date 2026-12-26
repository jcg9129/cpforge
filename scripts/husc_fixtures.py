"""Rebuild HUSC fl-theme fixtures written from scratch from the site contract."""
import html
from pathlib import Path
from boj_fixtures import toml

ROOT = Path(__file__).resolve().parent.parent / 'tests/fixtures/sites/husc'
URL = 'https://coder.husc.edu.vn/problem/sum1'
PAIRS = [('1 2\n', '3\n'), ('4 7\n', '11\n')]
LIMITS = [('Giới hạn thời gian', '3,0 s'), ('Giới hạn bộ nhớ', '256 MB')]


def side(kind, number, value, *, nested=False):
    number = '' if number is None else f' {number}'
    pre = f'<pre>{html.escape(value, quote=False)}</pre>'
    return ('<div class="fl-sample"><div class="fl-sample__head">'
            f'<h5>Sample {kind}{number}</h5>' + (pre if nested else '') + '</div>' +
            ('' if nested else pre) + '</div>')


def sample_list(pairs=PAIRS, *, numbered=True):
    assert len(set(pairs)) == len(pairs)
    return ''.join(side('Input', k if numbered else None, a) + side('Output', k if numbered else None, b)
                   for k, (a, b) in enumerate(pairs, 1))


def stats(limits=LIMITS):
    return ''.join(f'<div class="fl-stat"><dt>{label}</dt><dd>{value}</dd></div>' for label, value in limits)


def page(*, title='Tổng đèn', limits=LIMITS, samples=None, prose='', statement=True):
    content = ('<div class="fl-problem-statement__text"><p>Count lanterns on two streets.</p>' + prose +
               (sample_list() if samples is None else samples) + '</div>') if statement else prose
    return ('<!doctype html><html lang="vi"><head><meta charset="utf-8"></head><body>'
            f'<h1 class="fl-page-header__title">{html.escape(title)}</h1>' + stats(limits) + content + '</body></html>\n')


def case(name, body=None, *, pairs=PAIRS, title='Tổng đèn', time_ms=3000, memory_bytes=256 << 20,
         warnings=(), kind='batch', failure=None, reason='', input_url=URL, wire=True, status=200, headers=()):
    directory = ROOT / name
    directory.mkdir(parents=True, exist_ok=True)
    if failure:
        expected = {'failure': failure, 'reason': reason}
    else:
        assert len(set(pairs)) == len(pairs)
        expected = {'identity': 'husc:sum1', 'url': URL, 'kind': kind,
                    'limits': {k: v for k, v in [('time_ms', time_ms), ('memory_bytes', memory_bytes)] if v is not None},
                    'availability': {'title': title is not None, 'kind': True, 'time_ms': time_ms is not None,
                                     'memory_bytes': memory_bytes is not None},
                    'warnings': list(warnings), 'samples': [{'input': a, 'answer': b} for a, b in pairs]}
        if title is not None:
            expected['title'] = title
    record = f'adapter = "husc"\ninput = {toml(input_url)}\nselection = "problem"\nexpect = {toml(expected)}\n'
    if wire:
        body = page() if body is None else body
        (directory / 'body-0.html').write_text(body, encoding='utf-8', newline='')
        exchange = {'url': URL, 'conditional': False, 'status': status,
                    'headers': [['Content-Type', 'text/html; charset=utf-8']] + list(headers),
                    'body': 'body-0.html', 'body_encoding': 'identity'}
        record += '\n[[exchange]]\n' + ''.join(f'{key} = {toml(value)}\n' for key, value in exchange.items())
    (directory / 'case.toml').write_text(record, encoding='utf-8', newline='\n')


def main():
    case('ordinary')
    case('http-input', input_url=URL.replace('https:', 'http:') + '/?locale=vi#statement')
    one = PAIRS[:1]
    case('unnumbered', page(samples=sample_list(one, numbered=False)), pairs=one)
    for name, value, ms in [('decimal-dot', '3.0 s', 3000), ('fractional-time', '1.5 s', 1500),
                            ('compact-time', '1s', 1000), ('millisecond', '0.001 s', 1)]:
        case(name, page(limits=[(LIMITS[0][0], value), LIMITS[1]]), time_ms=ms)
    for value, expected in [('512M', 512 << 20), ('512 KB', 512 << 10), ('512K', 512 << 10),
                             ('1 GB', 1 << 30), ('1G', 1 << 30)]:
        case('memory-' + value.replace(' ', '').lower(), page(limits=[LIMITS[0], (LIMITS[1][0], value)]), memory_bytes=expected)
    case('english-limits', page(limits=[('Time limit', '1.5 s'), ('Memory limit', '512M')]),
         time_ms=1500, memory_bytes=512 << 20)
    for name, value in [('zero', '0s'), ('sub-ms', '0.0005 s'), ('bad-unit', '3 ms'), ('bad-number', '3.0.0 s'),
                        ('no-fraction', '3. s'), ('negative', '-1s'), ('overflow', '999999999999999999999s')]:
        case('time-' + name, page(limits=[(LIMITS[0][0], value), LIMITS[1]]), time_ms=None,
             warnings=['limits_unparsed{time_ms}'])
    for name, value in [('fraction', '1.5G'), ('zero', '0M'), ('bad-unit', '256 mb'), ('bad-number', 'many MB'),
                        ('overflow', '999999999999999999999G')]:
        case('memory-' + name, page(limits=[LIMITS[0], (LIMITS[1][0], value)]), memory_bytes=None,
             warnings=['limits_unparsed{memory_bytes}'])
    for field, index in [('time_ms', 0), ('memory_bytes', 1)]:
        changes = {field: None, 'warnings': [f'limits_unparsed{{{field}}}']}
        case('missing-' + field, page(limits=[LIMITS[1-index]]), **changes)
        case('empty-' + field, page(limits=[(label, '' if k == index else value)
                                           for k, (label, value) in enumerate(LIMITS)]), **changes)
        label = 'Time limit' if index == 0 else 'Memory limit'
        case('duplicate-' + field, page(limits=LIMITS + [(label, '1s' if index == 0 else '1M')]),
             failure='unrecognized', reason='markers')
    case('duplicate-dd', page().replace('3,0 s</dd>', '3,0 s</dd><dd>2s</dd>'), time_ms=None,
         warnings=['limits_unparsed{time_ms}'])
    case('missing-dd', page().replace('<dd>3,0 s</dd>', ''), time_ms=None, warnings=['limits_unparsed{time_ms}'])
    case('title-collapsed', page(title='  Tổng\n  đèn  '))
    case('title-empty', page(title=''), title=None, warnings=['title_unparsed'])
    case('title-1024', page(title='đ' * 512), title='đ' * 512)
    case('title-over-1024', page(title='đ' * 513), title=None, warnings=['title_unparsed'])
    case('missing-title', page().replace('fl-page-header__title', 'other'), failure='unrecognized', reason='markers')
    case('duplicate-title', page().replace('</body>', '<h1 class="fl-page-header__title">Other</h1></body>'),
         failure='unrecognized', reason='markers')
    for name, reference in [('script', '<script>const file="/problem/sum1/pdfdata/statements.pdf";</script>'),
                            ('attribute', '<iframe src="/problem/sum1/pdfdata/statements.pdf"></iframe>'),
                            ('comment', '<!-- /pdfdata/statements.pdf -->')]:
        case('pdf-only-' + name, page(statement=False, prose=reference), failure='unsupported', reason='statement_attachment')
    case('missing-statement', page(statement=False), failure='unrecognized', reason='markers')
    case('duplicate-statement', page().replace('</body>', '<div class="fl-problem-statement__text"></div></body>'),
         failure='unrecognized', reason='markers')
    case('text-and-pdf', page(prose='<a href="/problem/sum1/pdfdata/statements.pdf">PDF</a>'))
    broken = {
        'pre-inside-head': side('Input', 1, '1\n', nested=True) + side('Output', 1, '2\n'),
        'output-first': side('Output', 1, '2\n') + side('Input', 1, '1\n'),
        'two-inputs': side('Input', 1, '1\n') + side('Input', 1, '2\n'),
        'wrong-number': side('Input', 1, '1\n') + side('Output', 2, '2\n'),
        'wrong-first-number': side('Input', 2, '1\n') + side('Output', 2, '2\n'),
        'mixed-numbering': side('Input', 1, '1\n') + side('Output', None, '2\n'),
        'input-only': side('Input', 1, '1\n'),
        'missing-pre': side('Input', 1, '1\n').replace('<pre>1\n</pre>', '') + side('Output', 1, '2\n'),
        'missing-head': side('Input', 1, '1\n').replace('fl-sample__head', 'other'),
        'missing-h5': side('Input', 1, '1\n').replace('h5>', 'h4>'),
        'bad-heading': side('Input', 1, '1\n').replace('Sample Input', 'Example Input'),
    }
    for name, samples in broken.items():
        case(name, page(samples=samples), failure='parser_failure', reason='pairing')
    case('interactive', page(prose='<p>This is an interactive problem.</p>', samples=broken['pre-inside-head']),
         kind='interactive', pairs=[], warnings=['interactive_samples_skipped'])
    case('tolerance', page(prose='<p>Absolute error must be small.</p>'), warnings=['tolerance_hint'])
    case('multiple-answers', page(prose='<p>Print any valid answer.</p>'), warnings=['multiple_answers_hint'])
    case('no-samples', page(samples=''), pairs=[], warnings=['no_samples'])
    case('outside-statement', page(samples='').replace('</body>', sample_list() + '</body>'), pairs=[], warnings=['no_samples'])
    case('canonical-bytes', page(samples=side('Input', 1, '  a\r\nb\rc\n\n').replace(
        '  a\r\nb\rc\n\n', '<span>  a&nbsp;&amp;</span>\r\nb<br>c\n\n') + side('Output', 1, '')),
         pairs=[('  a &\nb\nc\n\n', '')])
    for count in [64, 65]:
        pairs = [(f'{k} 1\n', f'{k+1}\n') for k in range(1, count+1)]
        if count == 64:
            case('samples-64', page(samples=sample_list(pairs)), pairs=pairs)
        else:
            case('samples-65', page(samples=sample_list(pairs)), failure='parser_failure', reason='too_many_samples')
    case('http-404', '<h1>Không tìm thấy trang</h1>', status=404, failure='not_found')
    case('login-redirect', '', status=302, headers=[['Location', '/accounts/login/?next=/problem/sum1']], failure='auth_required')
    case('other-problem-redirect', '', status=302, headers=[['Location', '/problem/sum2']], failure='unrecognized', reason='redirect')
    case('challenge', '<div id="challenge-running"></div>', failure='challenge')
    paths = {'contest': '/contest/round1', 'contest-descendant': '/contest/round1/ranking',
             'pdf': '/problem/sum1/pdf', 'pdfdata': '/problem/sum1/pdfdata/statements.pdf',
             'root-pdfdata': '/pdfdata/statements.pdf', 'submit': '/problem/sum1/submit', 'root-submit': '/submit',
             'problems': '/problems', 'user': '/user/someone', 'api': '/api/problem/list',
             'uppercase': '/problem/Sum1', 'hyphen': '/problem/a-b', 'long-code': '/problem/' + 'a'*21,
             'empty-code': '/problem/', 'contest-bare': '/contest', 'double-slash': '/problem/sum1//'}
    for name, path in paths.items():
        case('unsupported-' + name, input_url='https://coder.husc.edu.vn' + path, wire=False, failure='unsupported',
             reason='contest_no_parser' if name in ['contest', 'contest-descendant'] else 'url')
    case('unsupported-www', input_url='https://www.coder.husc.edu.vn/problem/sum1', wire=False, failure='unsupported', reason='url')


if __name__ == '__main__':
    main()
