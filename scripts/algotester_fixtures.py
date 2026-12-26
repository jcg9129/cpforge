"""Rebuild invented Algotester archive pages; no network or real statement text."""
import html
from pathlib import Path
from boj_fixtures import toml

ROOT = Path(__file__).resolve().parents[1] / 'tests/fixtures/sites/algotester'
URL = 'https://algotester.com/en/ArchiveProblem/DisplayWithFile/40500'
PAIRS = [('2\n3 5\n', '8\n'), ('3\n2 4 9\n', '15\n')]


def samples(pairs=PAIRS):
    assert len(set(pairs)) == len(pairs)
    def cell(text):
        return html.escape(text, quote=False).replace('\n', '&#13;&#10;')
    return '<table class="sample-test-table">' + ''.join(
        f'<tr class="sample-test-content"><td id="i_{k}">{cell(a)}</td><td id="o_{k}">{cell(b)}</td></tr>'
        for k, (a, b) in enumerate(pairs, 1)) + '</table>'


def page(*, title='Lantern totals', limits='Limits: 2 sec., 256 MiB', table=None, prose=''):
    line = '' if limits is None else f'<i>{html.escape(limits)}</i>'
    return ('<!doctype html><html lang="en"><head><meta charset="utf-8"></head><body>'
            f'<div class="statement-html"><h1 class="problem-name">{html.escape(title)}</h1>{line}'
            '<p class="preserve-formatting">Add the lantern counts. <span class="math inline">\\(a+b\\)</span></p>'
            '<h1>Input</h1><p>Read the counts.</p><h1>Output</h1><p>Print their sum.</p>'
            '<h1>Constraints</h1><p>The counts are positive.</p>' + prose + '<h1>Samples</h1>' +
            (samples() if table is None else table) + '</div></body></html>\n')


def case(name, body=None, *, pairs=PAIRS, title='Lantern totals', time_ms=2000, memory_bytes=256 << 20,
         warnings=(), kind='batch', failure=None, reason='', input_url=URL, wire=True, status=200, headers=(), content_type='text/html; charset=utf-8'):
    directory = ROOT / name
    directory.mkdir(parents=True, exist_ok=True)
    if failure:
        expected = {'failure': failure, 'reason': reason}
    else:
        assert len(set(pairs)) == len(pairs)
        expected = {'identity': 'algotester:40500', 'url': URL, 'kind': kind,
                    'limits': {k: v for k, v in [('time_ms', time_ms), ('memory_bytes', memory_bytes)] if v is not None},
                    'availability': {'title': title is not None, 'kind': True, 'time_ms': time_ms is not None,
                                     'memory_bytes': memory_bytes is not None},
                    'warnings': list(warnings), 'samples': [{'input': a, 'answer': b} for a, b in pairs]}
        if title is not None:
            expected['title'] = title
    record = f'adapter = "algotester"\ninput = {toml(input_url)}\nselection = "problem"\nexpect = {toml(expected)}\n'
    if wire:
        (directory / 'body-0.html').write_text(page() if body is None else body, encoding='utf-8', newline='')
        exchange = {'url': URL, 'conditional': False, 'status': status,
                    'headers': [['Content-Type', content_type]] + list(headers),
                    'body': 'body-0.html', 'body_encoding': 'identity'}
        record += '\n[[exchange]]\n' + ''.join(f'{key} = {toml(value)}\n' for key, value in exchange.items())
    (directory / 'case.toml').write_text(record, encoding='utf-8', newline='\n')


def main():
    case('ordinary')
    for name, path in [('uk-input', '/uk/ArchiveProblem/DisplayWithFile/40500'),
                       ('editor-input', '/ArchiveProblem/DisplayWithEditor/40500'),
                       ('uk-editor-input', '/uk/ArchiveProblem/DisplayWithEditor/40500'),
                       ('other-language', '/fr/ArchiveProblem/DisplayWithFile/40500')]:
        case(name, input_url='http://algotester.com' + path + '/?locale=uk#samples')
    case('fractional-limits', page(limits='Limits: 1.5 sec., 512 MiB'), time_ms=1500, memory_bytes=512 << 20)
    case('memory-mb', page(limits='Limits: 2 sec., 64 MB'), memory_bytes=64 << 20)
    case('memory-kib', page(limits='Limits: 2 sec., 1024 KiB'), memory_bytes=1024 << 10)
    for name, value in [('zero', '0'), ('negative', '-1'), ('bad', 'many'), ('exponent', '1e2'),
                        ('no-fraction', '1.'), ('sub-ms', '0.0005'), ('overflow', '9999999999999999999999999')]:
        case('time-' + name, page(limits=f'Limits: {value} sec., 256 MiB'), time_ms=None,
             warnings=['limits_unparsed{time_ms}'])
    case('millisecond', page(limits='Limits: 0.001 sec., 256 MiB'), time_ms=1)
    for name, value in [('zero', '0 MiB'), ('negative', '-1 MiB'), ('fraction', '1.5 MiB'), ('bad', 'many MiB'),
                        ('unit', '64 mib'), ('overflow', '99999999999999999999 MiB')]:
        case('memory-' + name, page(limits=f'Limits: 2 sec., {value}'), memory_bytes=None,
             warnings=['limits_unparsed{memory_bytes}'])
    for name, line in [('malformed-limits', 'Limits: unknown'), ('missing-limits', None)]:
        case(name, page(limits=line), time_ms=None, memory_bytes=None,
             warnings=['limits_unparsed{time_ms}', 'limits_unparsed{memory_bytes}'])
    case('first-limits-line', page().replace('<i>Limits:', '<i>Other metadata</i><i>Limits:').replace(
        '<h1>Input</h1>', '<i>Limits: 99 sec., 99 MiB</i><h1>Input</h1>'))
    case('title-collapsed', page(title='  Lantern\n totals  '))
    case('title-empty', page(title=''), title=None, warnings=['title_unparsed'])
    case('title-1024', page(title='é' * 512), title='é' * 512)
    case('title-over-1024', page(title='é' * 513), title=None, warnings=['title_unparsed'])
    for name, body in [('missing-title', page().replace('problem-name', 'other')),
                       ('duplicate-title', page().replace('<h1>Input', '<h1 class="problem-name">Other</h1><h1>Input')),
                       ('duplicate-statement', page().replace('</body>', '<div class="statement-html"></div></body>')),
                       ('duplicate-tables', page(table=samples() + samples([('7\n', '14\n')]))),
                       ('no-markers', '<main>Nothing to parse here.</main>')]:
        case(name, body, failure='unrecognized', reason='markers')
    case('outside-title', page().replace('<body>', '<body><h1 class="problem-name">Navigation</h1>'))
    for name, body in [('not-found', '<div class="box-danger"><h4>Entry Not Found</h4></div>'),
                       ('not-found-collapsed', '<div class="box-danger"><h4> Entry\n Not  Found </h4></div>'),
                       ('not-found-message', '<main><p>Entry Not Found</p></main>')]:
        case(name, body, failure='not_found')
    case('not-found-with-statement', page(prose='<div class="box-danger"><h4>Entry Not Found</h4></div>'))
    for name, table in [('missing-output', samples().replace('id="o_1"', 'id="other"')),
                        ('mismatched-suffix', samples().replace('id="o_1"', 'id="o_9"')),
                        ('duplicate-input', samples().replace('<td id="o_1">', '<td id="i_2">4</td><td id="o_1">')),
                        ('empty-suffix', samples().replace('id="i_1"', 'id="i_"'))]:
        case(name, page(table=table), failure='parser_failure', reason='pairing')
    case('no-samples', page(table=''), pairs=[], warnings=['no_samples'])
    case('empty-table', page(table=samples([])), pairs=[], warnings=['no_samples'])
    case('table-after-statement', page(table='').replace('</body>', samples() + '</body>'))
    case('interactive', page(prose='<p>This is an interactive problem.</p>', table=samples().replace('id="o_1"', 'id="other"')),
         kind='interactive', pairs=[], warnings=['interactive_samples_skipped'])
    case('tolerance', page(prose='<p>Absolute error must be small.</p>'), warnings=['tolerance_hint'])
    case('multiple-answers', page(prose='<p>Print any valid answer.</p>'), warnings=['multiple_answers_hint'])
    hint_pair = [('this is an interactive problem\nabsolute error\n', 'any valid answer\n')]
    case('sample-hints-ignored', page(table=samples(hint_pair)), pairs=hint_pair)
    case('canonical-bytes', page(table='<table class="sample-test-table"><tr class="sample-test-content">'
         '<td id="i_7"><span>  a&nbsp;&amp;</span>&#13;&#10;b<br>c&#13;d\n\n</td><td id="o_7"></td></tr></table>'),
         pairs=[('  a &\nb\nc\nd\n\n', '')])
    for count in [64, 65]:
        pairs = [(f'{k}\n', f'{k * 2}\n') for k in range(1, count + 1)]
        if count == 64:
            case('samples-64', page(table=samples(pairs)), pairs=pairs)
        else:
            case('samples-65', page(table=samples(pairs)), failure='parser_failure', reason='too_many_samples')
    case('unsupported-charset', page().replace('charset="utf-8"', 'charset="windows-1251"'),
         failure='unsupported', reason='charset', content_type='text/html')
    case('http-404', '<h1>Missing</h1>', status=404, failure='not_found')
    case('login-redirect', '', status=302, headers=[['Location', '/en/Account/LogIn?returnUrl=/archive']], failure='auth_required')
    case('login-middle-path', '', status=302, headers=[['Location', '/uk/Account/LogIn/continue']], failure='auth_required')
    case('other-problem-redirect', '', status=302, headers=[['Location', '/en/ArchiveProblem/DisplayWithFile/40501']],
         failure='unrecognized', reason='redirect')
    case('offsite-redirect', '', status=302, headers=[['Location', 'https://example.invalid/problem']],
         failure='network', reason='redirect_offsite')
    case('challenge', '<div id="challenge-running"></div>', failure='challenge')
    case('challenge-before-not-found', '<div id="challenge-running"></div><h4>Entry Not Found</h4>', failure='challenge')
    for name, path in [('contest', '/en/Contest/123'), ('contest-problem', '/uk/ContestProblem/456')]:
        case(name, input_url='https://algotester.com' + path, wire=False, failure='unsupported', reason='contest_no_parser')
    for name, path in [('zero', '/ArchiveProblem/DisplayWithFile/0'), ('leading-zero', '/ArchiveProblem/DisplayWithFile/040500'),
                       ('too-long', '/ArchiveProblem/DisplayWithFile/10000000'), ('uppercase-language', '/UK/ArchiveProblem/DisplayWithFile/40500'),
                       ('other-path', '/ArchiveProblem/Other/40500')]:
        case('unsupported-' + name, input_url='https://algotester.com' + path, wire=False, failure='unsupported', reason='url')


if __name__ == '__main__':
    main()
