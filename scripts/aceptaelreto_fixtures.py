"""Synthetic Acepta el Reto pages from the task contract; no real pages or network."""
from pathlib import Path
from boj_fixtures import toml

ROOT = Path(__file__).resolve().parent.parent / 'tests/fixtures/sites/aceptaelreto'
URL = 'https://aceptaelreto.com/problem/statement.php?id=100'
PAIR = [('1 2\n', '3\n')]
TITLE = 'Suma sintética'


def page(*, title=TITLE, time='2,000 s', memory='65536 KiB',
         input='1 2', output='3', prose='Suma los valores.'):
    return ('<!doctype html><html><head><meta charset=utf-8><title>Ignored - ¡Acepta el reto!</title></head><body>'
            '<noscript><h1>¡Acepta el reto!</h1></noscript><div class=col-md-10>'
            '<h1>' + title + '</h1><div id=exercise><div class=limits>'
            '<small>Tiempo máximo: ' + time + '</small>'
            '<small>Memoria máxima: ' + memory + '</small></div>'
            '<p>' + prose + '</p><div id=inputDescription>Valores de entrada.</div>'
            '<div id=outputDescription>El resultado.</div>'
            '<div id=sampleIn><pre>' + input + '</pre></div>'
            '<div id=sampleOut><pre>' + output + '</pre></div></div></div></body></html>')


def case(name, raw=None, *, url=URL, native='100', pairs=None, title=TITLE,
         time_ms=2000, memory_bytes=67108864, warnings=None,
         failure=None, reason='', wire=True, exchanges=None):
    directory = ROOT / name
    directory.mkdir(parents=True, exist_ok=True)
    canonical = 'https://aceptaelreto.com/problem/statement.php?id=' + native
    if failure:
        expected = {'failure': failure, 'reason': reason}
    else:
        pairs = PAIR if pairs is None else pairs
        assert len(pairs) == len(set(pairs)), 'sample pairs must be distinct'
        expected = {'identity': 'aceptaelreto:' + native, 'url': canonical, 'kind': 'batch',
                    'limits': {k: v for k, v in [('time_ms', time_ms), ('memory_bytes', memory_bytes)] if v is not None},
                    'availability': {'title': title is not None, 'kind': True,
                                     'time_ms': time_ms is not None, 'memory_bytes': memory_bytes is not None},
                    'warnings': warnings or [], 'samples': [{'input': a, 'answer': b} for a, b in pairs]}
        if title is not None:
            expected['title'] = title
    record = f'adapter = "aceptaelreto"\ninput = {toml(url)}\nselection = "problem"\nexpect = {toml(expected)}\n'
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
    case('ordinary')  # Includes the noscript h1 before the real title.
    case('time-range', page(time='1,000-2,000 s'))
    case('reversed-time-range', page(time='2,000-1,000 s'))
    case('decimal-comma', page(time='0,500 s'), time_ms=500)
    case('whole-seconds', page(time='2 s'))
    case('exact-ms', page(time='0,001000 s'), time_ms=1)
    case('canonical-bytes', page(input='\n  7 &amp; 8 \r\n 9&lt;10\r\n', output='&aacute; &#241;'),
         pairs=[('  7 & 8 \n 9<10\n', 'á ñ\n')])
    case('multiple-cases-one-pair', page(input='3\n1 2\n3 4\n5 6\n', output='3\n7\n11\n'),
         pairs=[('3\n1 2\n3 4\n5 6\n', '3\n7\n11\n')])
    case('h1-after-exercise', page() + '<h1>Ignored footer</h1>')
    case('collapsed-title', page(title='  Suma\n  sint&eacute;tica  '))
    for name, title in [('empty-title', ''), ('long-title', 'á' * 513)]:
        case(name, page(title=title), title=None, warnings=['title_unparsed'])
    case('title-1024', page(title='á' * 512), title='á' * 512)
    case('no-heading', page().replace('<h1>', '<h2>').replace('</h1>', '</h2>'),
         title=None, warnings=['title_unparsed'])
    for name, value in [('bad-time-dot', '2.000 s'), ('bad-time-unit', '2 seg'),
                        ('zero-time', '0,000 s'), ('fractional-ms', '0,0005 s'),
                        ('overflow-time', '999999999999999999999 s'), ('empty-fraction', '2, s'),
                        ('bad-range', '1,000-2,000-3,000 s'), ('negative-time', '-1 s')]:
        case(name, page(time=value), time_ms=None, warnings=['limits_unparsed{time_ms}'])
    for name, value in [('bad-memory', '64 MB'), ('zero-memory', '0 KiB'),
                        ('overflow-memory', '9223372036854775807 KiB'), ('decimal-memory', '65536,0 KiB')]:
        case(name, page(memory=value), memory_bytes=None, warnings=['limits_unparsed{memory_bytes}'])
    for name, small, field in [('missing-time-small', '<small>Tiempo máximo: 2,000 s</small>', 'time_ms'),
                               ('missing-memory-small', '<small>Memoria máxima: 65536 KiB</small>', 'memory_bytes')]:
        case(name, page().replace(small, ''), **{field: None}, warnings=[f'limits_unparsed{{{field}}}'])
    case('missing-both-smalls', page().replace('<small>', '<span>').replace('</small>', '</span>'),
         time_ms=None, memory_bytes=None, warnings=['limits_unparsed{time_ms}', 'limits_unparsed{memory_bytes}'])
    case('duplicate-time-small', page().replace('</small>', '</small><small>Tiempo máximo: 1 s</small>', 1),
         time_ms=None, warnings=['limits_unparsed{time_ms}'])
    case('outside-limits-ignored', '<div class=limits><small>Tiempo máximo: bad</small></div>' + page())
    for marker in ['exercise', 'inputDescription', 'outputDescription', 'sampleIn', 'sampleOut']:
        case('missing-' + marker, page().replace('id=' + marker + '>', 'id=other>'), failure='unrecognized', reason='markers')
        case('duplicate-' + marker, page() + '<div id=' + marker + '></div>', failure='unrecognized', reason='markers')
    case('missing-limits', page().replace('class=limits', 'class=other'), failure='unrecognized', reason='markers')
    case('duplicate-limits', page().replace('<div class=limits>', '<div class=limits></div><div class=limits>'), failure='unrecognized', reason='markers')
    case('two-pre-input', page(input='1</pre><pre>2'), failure='parser_failure', reason='pairing')
    case('two-pre-output', page(output='1</pre><pre>2'), failure='parser_failure', reason='pairing')
    case('empty-pre-input', page(input=''), failure='parser_failure', reason='pairing')
    case('empty-pre-output', page(output=''), failure='parser_failure', reason='pairing')
    case('missing-pre', page().replace('<pre>', '<code>').replace('</pre>', '</code>'), failure='parser_failure', reason='pairing')
    missing = '<div class=alert-danger>ERROR: Problema\n no encontrado</div>'
    case('unknown-id', missing, failure='not_found')
    case('no-markers', '<p>Página sintética vacía.</p>', failure='unrecognized', reason='markers')
    case('not-found-text-with-exercise', page(prose='Problema no encontrado'))
    case('challenge-first', missing + '<div id=challenge-running></div>', failure='challenge')
    case('tolerance-hint', page(prose='The absolute error must be small.'), warnings=['tolerance_hint'])
    case('multiple-answer-hint', page(prose='Print any valid solution.'), warnings=['multiple_answers_hint'])
    case('potw', url=URL + '&potw=1')
    case('reordered-query', url='http://aceptaelreto.com/problem/statement.php?potw=1&id=100&x=2#samples')
    case('www-input', url='http://WWW.ACEPTAELRETO.COM/problem/statement.php?id=100')
    case('static-input', url='https://aceptaelreto.com/pub/problems/v001/00/st/statements/Spanish/index.html')
    case('static-index', url='https://aceptaelreto.com/pub/problems/v009/07/st/statements/English/index.html', native='907')
    case('max-id', url=URL.replace('100', '999999'), native='999999')
    for name, path, reason in [('volume', '/problem/volumes.php?vol=1', 'contest_no_parser'),
                               ('category', '/problem/categories.php?cat=1', 'contest_no_parser'),
                               ('root', '/', 'url'), ('submit-input', '/problem/send.php?id=100', 'url'),
                               ('missing-id', '/problem/statement.php?potw=1', 'url'),
                               ('repeated-id', '/problem/statement.php?id=100&id=100', 'url'),
                               ('conflicting-id', '/problem/statement.php?id=100&id=101', 'url'),
                               ('statement-slash', '/problem/statement.php/?id=100', 'url'),
                               ('static-short-volume', '/pub/problems/v01/00/st/statements/Spanish/index.html', 'url'),
                               ('static-short-index', '/pub/problems/v001/0/st/statements/Spanish/index.html', 'url'),
                               ('static-below-minimum', '/pub/problems/v000/99/st/statements/Spanish/index.html', 'url')]:
        case(name, url='https://aceptaelreto.com' + path, wire=False, failure='unsupported', reason=reason)
    for native in ['99', '0100', '1000000', '0', '-100', '1a0']:
        case('invalid-id-' + native, url=URL.replace('100', native), wire=False, failure='unsupported', reason='url')
    for name, target, failure, reason in [('login-redirect', '/bin/login.php?next=100', 'auth_required', ''),
                                           ('login-prefix-redirect', '/bin/login/next', 'auth_required', ''),
                                           ('other-id-redirect', '?id=101', 'unrecognized', 'redirect'),
                                           ('offsite-redirect', 'https://other.invalid/problem/statement.php?id=100', 'network', 'redirect_offsite')]:
        case(name, exchanges=[(URL, 302, [['Location', target]], '')], failure=failure, reason=reason)
    target = URL + '&potw=1'
    case('same-id-redirect', exchanges=[(URL, 302, [['Location', target]], ''), (target, 200, [], page())])


if __name__ == '__main__':
    main()
