"""Synthetic infoarena wiki pages, written from the task description only."""
from pathlib import Path
from boj_fixtures import toml

ROOT = Path(__file__).resolve().parent.parent / 'tests/fixtures/sites/infoarena'
SLUG = 'suma'
URL = 'https://infoarena.ro/problema/' + SLUG
PAIR = [('1 2\n', '3\n')]
IO = {'input': 'suma.in', 'output': 'suma.out'}
ROW = '<tr><td>1 2<br />\n</td><td>3</td></tr>'


def example(rows=ROW):
    return '<table class=example><tr><th>suma.in</th><th>suma.out</th></tr>' + rows + '</table>'


def page(*, io='suma.in, suma.out', time='1.25 sec', memory='65536 kbytes',
         samples=None, extra='', title='Suma sintetică', prose='Adună valorile.'):
    meta = ('<table><tr><td><strong>Fişierul intrare/ieşire:</strong></td><td>' + io + '</td>'
            '<td>Timp execuţie pe test</td><td>' + time + '</td></tr>'
            '<tr><td>Limită de memorie</td><td>' + memory + '</td></tr>'
            '<tr><td>Sursă</td><td>Arhivă sintetică</td></tr>' + extra + '</table>')
    return ('<!doctype html><meta charset=utf-8><h1>Logo outside main</h1>'
            '<table class=form><tr><td>Fişierul intrare/ieşire:</td><td>../ignored.in, ignored.out</td>'
            '<td>Timp execuţie pe test</td><td>999 sec</td></tr>'
            '<tr><td>Limită de memorie</td><td>1 kbytes</td></tr></table>'
            '<div id=main><h1>' + title + '<br /></h1><div class=wiki_text_block>' + meta +
            '<p>' + prose + '</p>' + (example() if samples is None else samples) + '</div></div>')


def case(name, raw=None, *, pairs=None, warnings=None, time_ms=1250, memory_bytes=67108864,
         io=IO, title='Suma sintetică', failure=None, reason='', url=URL, slug=SLUG,
         wire=True, exchanges=None):
    directory = ROOT / name
    directory.mkdir(parents=True, exist_ok=True)
    canonical = 'https://infoarena.ro/problema/' + slug
    if failure:
        expect = {'failure': failure, 'reason': reason}
    else:
        pairs = PAIR if pairs is None else pairs
        assert len(set(pairs)) == len(pairs)
        expect = {'identity': 'infoarena:' + slug, 'url': canonical, 'kind': 'batch',
                  'limits': {k: v for k, v in [('time_ms', time_ms), ('memory_bytes', memory_bytes)] if v is not None},
                  'availability': {'title': title is not None, 'kind': True, 'time_ms': time_ms is not None, 'memory_bytes': memory_bytes is not None},
                  'warnings': warnings or [], 'samples': [{'input': a, 'answer': b} for a, b in pairs]}
        if title is not None:
            expect['title'] = title
        if io:
            expect['io'] = io
    record = f'adapter = "infoarena"\ninput = {toml(url)}\nselection = "problem"\nexpect = {toml(expect)}\n'
    if wire:
        exchanges = exchanges if exchanges is not None else [(canonical, 200, [], page() if raw is None else raw)]
        for i, (request, status, headers, body) in enumerate(exchanges):
            filename = f'body-{i}.html'
            (directory / filename).write_bytes(body.encode('utf-8'))
            exchange = {'url': request, 'conditional': False, 'status': status,
                        'headers': [['Content-Type', 'text/html; charset=utf-8']] + headers,
                        'body': filename, 'body_encoding': 'identity'}
            record += '\n[[exchange]]\n' + ''.join(f'{key} = {toml(value)}\n' for key, value in exchange.items())
    (directory / 'case.toml').write_text(record, encoding='utf-8', newline='\n')


def main():
    case('ordinary')  # also exercises logo h1, sidebar, br + source newline, and no final br
    case('stdio', page(io='stdin, stdout'), io=None)
    case('input-file-only', page(io='suma.in, stdout'), io={'input': 'suma.in'})
    case('output-file-only', page(io='stdin, suma.out'), io={'output': 'suma.out'})
    case('literal-file-names', page(io='suma  data.in, suma,out'), io={'input': 'suma  data.in', 'output': 'suma,out'})
    case('comma-below', page().replace('ş', 'ș').replace('ţ', 'ț'))
    case('two-sample-rows', page(samples=example(ROW + '<tr><td>7 8<br /></td><td>15<br /></td></tr>')),
         pairs=PAIR + [('7 8\n', '15\n')])
    case('two-example-tables', page(samples=example() + example('<tr><td>9 2</td><td>11</td></tr>')),
         pairs=PAIR + [('9 2\n', '11\n')])
    case('canonical-bytes', page(samples=example('<tr><td> \t7 &amp; 8 \t<br />\n 9&lt;10 <br />\r\n<br />\n</td><td> 376 \t</td></tr>')),
         pairs=[('7 & 8\n9<10\n', '376\n')])
    case('no-final-br', page(samples=example('<tr><td>42</td><td>376</td></tr>')), pairs=[('42\n', '376\n')])
    case('source-newlines', page(samples=example('<tr><td>1\r\n 2<br />\n3</td><td>6<br />\n</td></tr>')), pairs=[('1 2\n3\n', '6\n')])
    case('missing-io-label', page().replace('Fişierul intrare/ieşire:', 'Alte fişiere:'), failure='unrecognized', reason='markers')
    case('missing-memory-label', page().replace('Limită de memorie', 'Memorie necunoscută'), failure='unrecognized', reason='markers')
    case('duplicate-time-label', page(extra='<tr><td>Timp execuție pe test</td><td>2 sec</td></tr>'), failure='unrecognized', reason='markers')
    case('missing-time-label', page().replace('Timp execuţie pe test', 'Timp necunoscut'), failure='unrecognized', reason='markers')
    case('duplicate-memory-label', page(extra='<tr><td>Limită de memorie</td><td>100 kbytes</td></tr>'), failure='unrecognized', reason='markers')
    case('duplicate-io-label', page(extra='<tr><td>Fișierul intrare/ieșire:</td><td>stdin, stdout</td></tr>'), failure='unrecognized', reason='markers')
    case('fast-time', page(time='0.025 sec'), time_ms=25)
    case('large-memory', page(memory='256000 kbytes'), memory_bytes=262144000)
    for name, value in [('bad-time', '1 second'), ('zero-time', '0 sec'), ('fractional-ms', '0.0005 sec'), ('overflow-time', '99999999999999999999 sec')]:
        case(name, page(time=value), time_ms=None, warnings=['limits_unparsed{time_ms}'])
    for name, value in [('bad-memory', '64 MB'), ('overflow-memory', '9223372036854775807 kbytes'), ('zero-memory', '0 kbytes')]:
        case(name, page(memory=value), memory_bytes=None, warnings=['limits_unparsed{memory_bytes}'])
    for name, value in [('io-no-comma', 'suma.in suma.out'), ('invalid-file-name', '../x.in, suma.out'),
                        ('empty-input', ', suma.out'), ('empty-output', 'suma.in, '),
                        ('colliding-files', 'suma.in, SUMA.IN')]:
        case(name, page(io=value), failure='unsupported', reason='file_io')
    for name, rows in [('three-cells', '<tr><td>1</td><td>2</td><td>3</td></tr>'),
                       ('empty-cell', '<tr><td> <br />\n</td><td>3</td></tr>'),
                       ('one-cell', '<tr><td>1</td></tr>')]:
        case(name, page(samples=example(rows)), failure='parser_failure', reason='pairing')
    case('no-example', page(samples=''), pairs=[], warnings=['no_samples'])
    for count in [64, 65]:
        rows = ''.join(f'<tr><td>{i}</td><td>{i*i}</td></tr>' for i in range(1, count+1))
        if count == 64:
            case('samples-64', page(samples=example(rows)), pairs=[(f'{i}\n', f'{i*i}\n') for i in range(1, 65)])
        else:
            case('samples-65', page(samples=example(rows)), failure='parser_failure', reason='too_many_samples')
    case('empty-title', page(title=''), title=None, warnings=['title_unparsed'])
    case('long-title', page(title='x'*1025), title=None, warnings=['title_unparsed'])
    case('title-1024', page(title='x'*1024), title='x'*1024)
    for name, raw in [('duplicate-wiki', page().replace('</div></div>', '</div><div class=wiki_text_block></div></div>')),
                      ('missing-wiki', page().replace('class=wiki_text_block', 'class=other')),
                      ('duplicate-main-title', page().replace('<h1>Suma', '<h1>Extra</h1><h1>Suma')),
                      ('missing-main', page().replace('id=main', 'id=other')),
                      ('missing-metadata', page(samples='').replace('<table><tr>', '<section><tr>', 1))]:
        case(name, raw, failure='unrecognized', reason='markers')
    case('outside-wiki-ignored', page() + '<div class=wiki_text_block><table class=example><tr><th>input</th><th>output</th></tr><tr><td>99</td><td>100</td></tr></table></div>')
    case('nested-table-ignored', page().replace('<div class=wiki_text_block>', '<div class=wiki_text_block><section><table><tr><td>Timp execuţie pe test</td><td>bad</td></tr></table></section>'))
    case('rocket-loader', page() + '<script type="text/rocketscript">ignored</script>')
    case('tolerance-hint', page(prose='The absolute error must be small.'), warnings=['tolerance_hint'])
    case('multiple-answer-hint', page(prose='Print any valid solution.'), warnings=['multiple_answers_hint'])
    case('challenge', '<div id=challenge-running></div>', failure='challenge')
    case('www-input', url='http://WWW.INFOARENA.RO/problema/suma/')
    case('attachment-query', url=URL+'?action=attach-list#samples')
    for n in [54, 55]:
        slug = 'a'*n
        case(f'slug-{n}', url='https://infoarena.ro/problema/'+slug, slug=slug,
             **({'wire': False, 'failure': 'unsupported', 'reason': 'url'} if n == 55 else {}))
    for name, path, reason in [('contests', '/concursuri', 'contest_no_parser'), ('contests-suffix', '/concursuri/arhiva', 'contest_no_parser'),
                               ('round', '/runda/olimpiada', 'contest_no_parser'), ('archive', '/arhiva', 'url'),
                               ('archive-suffix', '/arhiva-educationala', 'url'), ('monitor', '/monitor', 'url'),
                               ('login', '/login', 'url'), ('user', '/utilizator/ana', 'url'), ('root', '/', 'url'),
                               ('uppercase-slug', '/problema/Suma', 'url'), ('leading-underscore', '/problema/_suma', 'url'),
                               ('double-slash', '/problema/suma//', 'url'), ('extra-path', '/problema/suma/edit', 'url')]:
        case(name, url='https://infoarena.ro'+path, wire=False, failure='unsupported', reason=reason)
    for name, target, failure, reason in [('unknown-edit', '?action=edit', 'not_found', ''),
                                           ('unknown-edit-params', '/problema/suma?x=1&action=edit&z=2', 'not_found', ''),
                                           ('unknown-edit-slash', '/problema/suma/?action=edit', 'not_found', ''),
                                           ('login-redirect', '/login?next=problem', 'auth_required', ''),
                                           ('other-problem-redirect', '/problema/alta?action=edit', 'unrecognized', 'redirect'),
                                           ('offsite-redirect', 'https://other.invalid/problema/suma?action=edit', 'network', 'redirect_offsite')]:
        case(name, exchanges=[(URL, 302, [['Location', target]], '')], failure=failure, reason=reason)
    final = URL+'?action=attach-list'
    case('same-problem-redirect', exchanges=[(URL, 302, [['Location', final]], ''), (final, 200, [], page())])


if __name__ == '__main__':
    main()
