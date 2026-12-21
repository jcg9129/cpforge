"""Build invented acmp skeletons as Windows-1251 bytes, without network access."""
import html
from pathlib import Path

from boj_fixtures import toml

ROOT = Path(__file__).resolve().parent.parent / 'tests/fixtures/sites/acmp'
URL = 'https://acmp.ru/index.asp?main=task&id_task=42'
PAIR = [('23 18\n', '41\n')]
META = '<meta http-equiv="Content-Type" content="text/html; charset=windows-1251">'


def pairs(count):
    return [(f'{23+i} {18+i}\n', f'{41+2*i}\n') for i in range(count)]


def page(samples=None, *, title=' Сумма   маршрутов ', number='42',
         limits='(Время: 1.5 сек. Память: 32 Мб Сложность: 17%)', markup=False):
    samples = PAIR if samples is None else samples
    table = ''
    if samples:
        table = '<h2>Примеры</h2><table class=main cellpadding=2 cellspacing=1><tr><th width=30>№</th><th>INPUT.TXT</th><th>OUTPUT.TXT</th></tr>'
        for k, (a, b) in enumerate(samples, 1):
            a, b = (a, b) if markup else (html.escape(a), html.escape(b))
            table += f'<tr class=white2><td align=center>{k}</td><td valign=top>{a}</td><td valign=top>{b}</td></tr>'
        table += '</table>'
    return ('<!doctype html>' + META + '<style>h1 {font-size: 24px;}</style>'
            + f'<table><tr><td>ЗАДАЧА №{number}</td></tr></table><h1>{html.escape(title)}</h1>'
            + f'<center><i>{limits}</i></center><p>Синтетическое условие.</p>' + table)


def case(name, body=None, *, samples=None, title='Сумма маршрутов', time=1500,
         memory=32 << 20, warnings=(), failure=None, reason='', status=200,
         headers=None, encoding='cp1251', input_url=URL):
    directory = ROOT / name
    directory.mkdir(parents=True, exist_ok=True)
    samples = PAIR if samples is None else samples
    assert len(samples) == len(set(samples)), 'sample pairs must be distinct'
    expected = dict(identity='acmp:42', url=URL, kind='batch',
                    limits={k: v for k, v in [('time_ms', time), ('memory_bytes', memory)] if v is not None},
                    availability=dict(title=title is not None, kind=True, time_ms=time is not None, memory_bytes=memory is not None),
                    warnings=list(warnings), samples=[dict(input=a, answer=b) for a, b in samples])
    if title is not None:
        expected['title'] = title
    if failure:
        expected = dict(failure=failure, reason=reason)
    record = f'adapter = "acmp"\ninput = {toml(input_url)}\nselection = "problem"\nexpect = {toml(expected)}\n'
    # str.encode("cp1251") is deliberate: source and metadata stay UTF-8;
    # the replay body models the site's legacy bytes, including Cyrillic.
    body = page() if body is None else body
    directory.joinpath('body-0.html').write_bytes(body.encode(encoding))
    exchange = dict(url=URL, conditional=False, status=status,
                    headers=headers if headers is not None else [['Content-Type', 'text/html']],
                    body='body-0.html', body_encoding='identity')
    record += '\n[[exchange]]\n' + ''.join(f'{k} = {toml(v)}\n' for k, v in exchange.items())
    directory.joinpath('case.toml').write_text(record, encoding='utf-8', newline='\n')


def main():
    case('ordinary')
    case('three-pairs', page([('2<br>40 7 31 5', '9'), ('13', '871'), ('21', '44')], markup=True),
         samples=[('2\n40 7 31 5\n', '9\n'), ('13\n', '871\n'), ('21\n', '44\n')])
    case('zero-pairs', page([]), samples=[], warnings=['no_samples'])
    case('not-found-200', '<!doctype html>' + META + '<center><font color=red><b>Задача №42 не найдена!</b></font></center>', failure='not_found')
    case('http-404', 'Нет задачи', status=404, failure='not_found')
    case('identity-mismatch', page(number='43'), failure='unrecognized', reason='markers')
    for status in (200, 403):
        case(f'challenge-{status}', '<title>Just a moment...</title>', status=status, failure='challenge')
    case('title-empty', page(title=''), title=None, warnings=['title_unparsed'])
    case('title-long', page(title='z' * 1025), title=None, warnings=['title_unparsed'])
    case('comma-time', page(limits='(Время: 0,5 сек. Память: 32 Мб Сложность: 7%)'), time=500)
    case('rounded-time', page(limits='Время: 0.5005 сек. Память: 32 Мб'), time=501)
    case('time-missing', page(limits='Память: 32 Мб'), time=None, warnings=['limits_unparsed{time_ms}'])
    case('memory-zero', page(limits='Время: 1.5 сек. Память: 0 Мб'), memory=None, warnings=['limits_unparsed{memory_bytes}'])
    case('limits-invalid', page(limits='Время: bad сек. Память: bad Мб'), time=None, memory=None,
         warnings=['limits_unparsed{time_ms}', 'limits_unparsed{memory_bytes}'])
    case('nbsp-limits', page(limits='(Время:\u00a01.5\u00a0сек. Память:\u00a032\u00a0Мб)'))
    case('limits-before-title', page().replace('<h1>', '<center><i>Время: 99 сек. Память: 99 Мб</i></center><h1>'))
    for name, body in [
        ('wrong-header', page().replace('INPUT.TXT', 'OTHER.TXT')),
        ('td-header', page().replace('<th', '<td').replace('</th>', '</td>')),
        ('k-out-of-order', page().replace('align=center>1', 'align=center>2')),
        ('missing-cell', page().replace('<td valign=top>41\n</td>', '')),
        ('duplicate-table', page() + '<table class=main><tr><td>extra</td></tr></table>'),
        ('empty-table', page().split('<h2>')[0] + '<table class=main></table>'),
    ]:
        case(name, body, failure='parser_failure', reason='pairing')
    for count in (64, 65):
        case(f'samples-{count}', page(pairs(count)), samples=pairs(count),
             **(dict(failure='parser_failure', reason='pairing') if count == 65 else {}))
    case('koi8-r', page().replace('charset=windows-1251', 'charset=koi8-r'), failure='unsupported', reason='charset')
    case('utf-8', page().replace(META, '<meta charset=utf-8>'), encoding='utf-8')
    case('content-type', page().replace(META, '<meta charset=koi8-r>'), headers=[['Content-Type', 'text/html; charset=cp1251']])
    case('canonical-bytes', page([('  Привет\t&amp;&nbsp;мир<br>С&#13;Д\r\n', 'ответ\r'), ('', 'пустой вход')], markup=True),
         samples=[('  Привет\t& мир\nС\nД\n', 'ответ\n'), ('', 'пустой вход\n')])
    case('empty-sides', page([('', '')]), samples=[('', '')])
    for name, body in [
        ('missing-title', page().replace('<h1>', '<h2>').replace('</h1>', '</h2>')),
        ('duplicate-title', page() + '<h1>Ещё</h1>'),
        ('missing-identity', page().replace('ЗАДАЧА №42', 'Другая надпись')),
        ('duplicate-identity', page() + '<table><tr><td>ЗАДАЧА №42</td></tr></table>'),
    ]:
        case(name, body, failure='unrecognized', reason='markers')
    case('login-redirect', '', status=302, headers=[['Location', '/login']], failure='auth_required')
    case('foreign-redirect', '', status=302, headers=[['Location', '/other']], failure='unrecognized', reason='redirect')
    # The real page nests the header cell in layout cells whose text also
    # starts with it; only the exact cell is the identity marker.
    case('nested-layout', page().replace(
        '<table><tr><td>ЗАДАЧА №42</td></tr></table>',
        '<table><tr><td valign=top><table><tr><td></td><td class=menu_title>ЗАДАЧА №42</td></tr><tr><td colspan=2>')
        + '</td></tr></table></td></tr></table>')
    case('bare-alias', input_url='http://www.acmp.ru/?id_task=42&ignored=yes&main=task#samples')


if __name__ == '__main__':
    main()
