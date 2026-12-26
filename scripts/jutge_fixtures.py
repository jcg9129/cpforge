"""Synthetic Jutge pandoc pages, written from scratch without network access."""
from pathlib import Path
from boj_fixtures import toml

ROOT = Path(__file__).resolve().parents[1] / 'tests/fixtures/sites/jutge'
URL = 'https://jutge.org/problems/P10047_en'
TITLE = 'Suma sintètica'
PAIRS = [('1 2\n', '3\n'), ('4 7\n', '11\n')]


def item(input, output):
    pair = '<pre>' + input + '</pre><pre>' + output + '</pre>'
    return ('<li class=list-group-item><div class=horizontal-view>' + pair + '</div>'
            '<div class=vertical-view>' + pair + '</div></li>')


def panel(items):
    return ('<div class="panel panel-default"><div class=panel-heading>Public test cases</div>'
            '<ul class=list-group>' + items + '</ul></div>')


def page(*, title=TITLE, native='P10047', prose='Add the supplied integers.', samples=None):
    samples = panel(''.join(item(a, b) for a, b in PAIRS)) if samples is None else samples
    return ('<!doctype html><html><head><meta charset=utf-8><title>Jutge.org - Synthetic</title>'
            '</head><body><h1 class=my-trim>' + title + '<small>' + native + '</small></h1>'
            '<div id=txt><p>' + prose + '</p><div class=statement-section><h2>Input</h2>'
            '<p>Two integers.</p></div><div class=statement-section><h2>Output</h2>'
            '<p>The sum.</p></div></div>' + samples + '</body></html>')


def case(name, raw=None, *, url=URL, lang='en', pairs=None, title=TITLE,
         warnings=None, failure=None, reason='', wire=True, exchanges=None):
    directory = ROOT / name
    directory.mkdir(parents=True, exist_ok=True)
    canonical = URL.removesuffix('en') + lang
    if failure:
        expected = {'failure': failure, 'reason': reason}
    else:
        pairs = PAIRS if pairs is None else pairs
        assert len(pairs) == len(set(pairs)), 'sample pairs must be distinct'
        expected = {'identity': 'jutge:P10047', 'url': canonical, 'kind': 'batch', 'limits': {},
                    'availability': {'title': title is not None, 'kind': True,
                                     'time_ms': False, 'memory_bytes': False},
                    'warnings': warnings or [], 'samples': [{'input': a, 'answer': b} for a, b in pairs]}
        if title is not None:
            expected['title'] = title
    record = f'adapter = "jutge"\ninput = {toml(url)}\nselection = "problem"\nexpect = {toml(expected)}\n'
    if wire:
        exchanges = exchanges if exchanges is not None else [(canonical, 200, [], page() if raw is None else raw)]
        for i, (request, status, headers, body) in enumerate(exchanges):
            filename = f'body-{i}.html'
            (directory / filename).write_text(body, encoding='utf-8', newline='')
            exchange = {'url': request, 'conditional': False, 'status': status,
                        'headers': [['Content-Type', 'text/html; charset=utf-8']] + headers,
                        'body': filename, 'body_encoding': 'identity'}
            record += '\n[[exchange]]\n' + ''.join(f'{key} = {toml(value)}\n' for key, value in exchange.items())
    (directory / 'case.toml').write_text(record, encoding='utf-8', newline='\n')


def main():
    case('ordinary')  # Both views and two distinct sample pairs.
    case('catalan', url=URL.removesuffix('en') + 'ca', lang='ca')
    case('bare-identity', url='jutge:P10047')
    case('www-http', url='http://WWW.JUTGE.ORG/problems/P10047_en/?ignored=1#samples')
    for language in ['es', 'fr', 'de', 'nl']:
        case('language-' + language, url=URL.removesuffix('en') + language, lang=language)
    case('canonical-bytes', page(samples=panel(item('\n  7 &amp; 8 \r\n\t9&lt;10\r\n', '&aacute; &#241;'))),
         pairs=[('  7 & 8 \n\t9<10\n', 'á ñ\n')])
    case('empty-pre', page(samples=panel(item('', '0'))), pairs=[('', '0\n')])
    case('collapsed-title', page(title='  Suma\n sint&egrave;tica  '))
    for name, title in [('empty-title', ''), ('long-title', 'á' * 513)]:
        case(name, page(title=title), title=None, warnings=['title_unparsed'])
    case('title-1024', page(title='á' * 512), title='á' * 512)
    case('title-id-mismatch', page(native='P10051'), failure='unrecognized', reason='markers')
    case('missing-small', page().replace('<small>P10047</small>', ''), failure='unrecognized', reason='markers')
    case('duplicate-small', page().replace('</small>', '</small><small>P10047</small>'), failure='unrecognized', reason='markers')
    for name, raw in [('missing-title', page().replace('class=my-trim', 'class=other')),
                      ('duplicate-title', page() + '<h1 class=my-trim>Other</h1>'),
                      ('missing-statement', page().replace('id=txt', 'id=other')),
                      ('duplicate-statement', page() + '<div id=txt></div>'),
                      ('missing-sections', page().replace('class=statement-section', 'class=other'))]:
        case(name, raw, failure='unrecognized', reason='markers')
    case('no-panel', page(samples=''), pairs=[], warnings=['no_samples'])
    case('no-items', page(samples=panel('')), pairs=[], warnings=['no_samples'])
    # The second view must never repair a broken horizontal pair.
    broken = item('1', '2').replace('<pre>2</pre>', '', 1)
    case('missing-output', page(samples=panel(broken)), failure='parser_failure', reason='pairing')
    for name, markup in [('no-horizontal', item('1', '2').replace('horizontal-view', 'other')),
                         ('three-pre', item('1</pre><pre>extra', '2')),
                         ('two-horizontal', item('1', '2').replace('</li>', '<div class=horizontal-view></div></li>'))]:
        case(name, page(samples=panel(markup)), failure='parser_failure', reason='pairing')
    for count in [64, 65]:
        pairs = [(f'{i}\n', f'{i + 1}\n') for i in range(count)]
        raw = page(samples=panel(''.join(item(a, b) for a, b in pairs)))
        if count == 64:
            case('samples-64', raw, pairs=pairs)
        else:
            case('samples-65', raw, failure='parser_failure', reason='too_many_samples')
    math = ('<math><semantics><mtext>Print any valid answer. Absolute error.</mtext>'
            '<annotation encoding="application/x-tex">x+y</annotation></semantics></math>')
    case('mathml', page(prose='Compute ' + math + '.'))
    case('mathml-tex-hints', page(prose=math.replace('x+y', r'\text{absolute error}; print any valid answer')),
         warnings=['tolerance_hint', 'multiple_answers_hint'])
    case('mathml-no-tex', page(prose=math.replace('encoding="application/x-tex"', 'encoding="other"')))
    case('hint-order', page(prose='absolute ' + math.replace('x+y', 'error') + ' is allowed.'),
         warnings=['tolerance_hint'])
    case('prose-hints', page(prose='The absolute error must be small. Print any valid answer.'),
         warnings=['tolerance_hint', 'multiple_answers_hint'])
    case('sample-hints-ignored', page(samples=panel(item('absolute error', 'print any valid answer'))),
         pairs=[('absolute error\n', 'print any valid answer\n')])
    missing = '<title>Jutge.org - </title><h1 class=my-trim></h1><div class=alert-danger>Wrong URL</div>'
    case('wrong-url', missing, failure='not_found')
    case('wrong-url-empty-txt', missing + '<div id=txt></div>', failure='not_found')
    case('no-markers', '<p>Synthetic unrelated page.</p>', failure='unrecognized', reason='markers')
    case('wrong-url-with-statement', page(prose='<div class=alert-danger>Wrong URL</div>'))
    case('challenge-first', missing + '<div id=challenge-running></div>', failure='challenge')
    case('http-404', exchanges=[(URL, 404, [], '')], failure='not_found')
    for name, path, reason in [('game', '/problems/G10047_en', 'kind'),
                               ('other-family', '/problems/X10047_ca', 'kind'),
                               ('pdf', '/problems/P10047_en/pdf', 'url'),
                               ('zip', '/problems/P10047_en/zip', 'url'),
                               ('competition', '/competitions/synthetic', 'contest_no_parser'),
                               ('competitions', '/competitions', 'contest_no_parser'),
                               ('root', '/', 'url'), ('bad-language', '/problems/P10047_it', 'url'),
                               ('missing-language', '/problems/P10047', 'url'),
                               ('short-id', '/problems/P1047_en', 'url'),
                               ('long-id', '/problems/P100047_en', 'url'),
                               ('double-slash', '/problems/P10047_en//', 'url')]:
        case(name, url='https://jutge.org' + path, wire=False, failure='unsupported', reason=reason)
    for name, target, failure, reason in [('login-redirect', '/login?next=synthetic', 'auth_required', ''),
                                           ('other-id-redirect', '/problems/P10051_en', 'unrecognized', 'redirect'),
                                           ('pdf-redirect', '/problems/P10047_en/pdf', 'unrecognized', 'redirect'),
                                           ('offsite-redirect', 'https://other.invalid/', 'network', 'redirect_offsite')]:
        case(name, exchanges=[(URL, 302, [['Location', target]], '')], failure=failure, reason=reason)
    target = URL + '/'
    case('same-id-redirect', exchanges=[(URL, 302, [['Location', target]], ''), (target, 200, [], page())])


if __name__ == '__main__':
    main()
