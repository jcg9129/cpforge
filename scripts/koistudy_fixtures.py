"""Synthetic KOI Study Rhymix pages, written from the contract, never fetched."""
import json
from pathlib import Path
from boj_fixtures import toml

ROOT = Path(__file__).resolve().parents[1] / 'tests/fixtures/sites/koistudy'
URL = 'https://koistudy.net/prob_page?NO=1'
PAIR = [('2 5\n', '7\n')]
EX = '입력\n2 5\n\n출력\n7\n'


def page(*, title='가상 합계', limits='Time Limit: 1000(ms) | Memory Limit: 128(MB)',
         ex=EX, prose='두 정수의 합을 구하세요.', data=None):
    data = {'background': prose, 'input': '정수 두 개.', 'output': '합계.', 'ex': ex} if data is None else data
    return ('<!doctype html><meta charset=utf-8><div class=title><h1>' + title + '</h1></div>'
            '<p>' + limits + '</p><script id=prob-data type=application/json>' +
            json.dumps(data, ensure_ascii=False) + '</script>')


def case(name, raw=None, *, pairs=None, warnings=None, title='가상 합계', time_ms=1000,
         memory_bytes=128 << 20, failure=None, reason='', url=URL, number='1',
         wire=True, status=200, headers=None):
    directory = ROOT / name
    directory.mkdir(parents=True, exist_ok=True)
    canonical = f'https://koistudy.net/prob_page?NO={number}'
    if failure:
        expect = {'failure': failure, 'reason': reason}
    else:
        pairs = PAIR if pairs is None else pairs
        assert len(set(pairs)) == len(pairs)
        expect = {'identity': 'koistudy:' + number, 'url': canonical, 'kind': 'batch',
                  'limits': {k: v for k, v in [('time_ms', time_ms), ('memory_bytes', memory_bytes)] if v is not None},
                  'availability': {'title': title is not None, 'kind': True, 'time_ms': time_ms is not None, 'memory_bytes': memory_bytes is not None},
                  'warnings': warnings or [], 'samples': [{'input': a, 'answer': b} for a, b in pairs]}
        if title is not None:
            expect['title'] = title
    record = f'adapter = "koistudy"\ninput = {toml(url)}\nselection = "problem"\nexpect = {toml(expect)}\n'
    if wire:
        (directory / 'body-0.html').write_text(page() if raw is None else raw, encoding='utf-8', newline='')
        exchange = {'url': canonical, 'conditional': False, 'status': status,
                    'headers': [['Content-Type', 'text/html; charset=utf-8']] + (headers or []),
                    'body': 'body-0.html', 'body_encoding': 'identity'}
        record += '\n[[exchange]]\n' + ''.join(f'{key} = {toml(value)}\n' for key, value in exchange.items())
    (directory / 'case.toml').write_text(record, encoding='utf-8', newline='\n')


def main():
    case('ordinary')
    case('two-pairs', page(ex=EX + '입력\n9 4\n출력\n13'), pairs=PAIR + [('9 4\n', '13\n')])
    case('explanation', page(ex=EX + '설명\n예시의 합은 7입니다.\n출력 아닌 문장'))
    case('between-explanation', page(ex='설명\n안내\n입력\n2 5\n설명\n중간\n출력\n7'))
    case('no-input', page(ex='입력\n없음\n출력\n42'), pairs=[('없음\n', '42\n')])
    case('crlf', page(ex='입력\r\n2 5\r\n\r\n출력\r\n7\r\n\r\n'))
    case('cr', page(ex='입력\r2 5\r출력\r7'))
    case('sample-bytes', page(ex='입력\n  a<&\t\n\n b\n \t\n출력\n\n x  \n\t'), pairs=[('  a<&\t\n\n b\n', '\n x  \n')])
    case('literal-unicode', page(ex='입력\na\u00a0b &amp;\n출력\n가'), pairs=[('a\u00a0b &amp;\n', '가\n')])
    case('empty-blocks', page(ex='입력\n\n출력\n'), pairs=[('\n', '\n')])
    case('inline-title', page(title='  가상 <em>합계</em> '))
    case('empty-title', page(title=''), title=None, warnings=['title_unparsed'])
    case('long-title', page(title='가' * 342), title=None, warnings=['title_unparsed'])
    case('duplicate-title', page() + '<div class=title><h1>다른 제목</h1></div>', failure='unrecognized', reason='markers')
    case('missing-title', page().replace('class=title', 'class=other'), failure='unrecognized', reason='markers')
    case('malformed-limits', page(limits='Time Limit: bad(ms) | Memory Limit: bad(MB)'), time_ms=None, memory_bytes=None,
         warnings=['limits_unparsed{time_ms}', 'limits_unparsed{memory_bytes}'])
    case('missing-limits', page(limits=''), time_ms=None, memory_bytes=None,
         warnings=['limits_unparsed{time_ms}', 'limits_unparsed{memory_bytes}'])
    for name, raw in [('head-limits', page(limits='').replace('<meta charset=utf-8>', '<meta charset=utf-8><title>Time Limit: 1000(ms) | Memory Limit: 128(MB)</title>')),
                      ('hidden-limits', page().replace('<p>', '<p hidden>')),
                      ('script-limits', page(limits='') + '<script>Time Limit: 1000(ms) | Memory Limit: 128(MB)</script>')]:
        case(name, raw, time_ms=None, memory_bytes=None, warnings=['limits_unparsed{time_ms}', 'limits_unparsed{memory_bytes}'])
    case('compact-limits', page(limits='Time Limit:25(ms)|Memory Limit:64(MB)'), time_ms=25, memory_bytes=64 << 20)
    case('zero-time', page(limits='Time Limit:0(ms)|Memory Limit:128(MB)'), time_ms=None, warnings=['limits_unparsed{time_ms}'])
    case('overflow-memory', page(limits='Time Limit:1000(ms)|Memory Limit:9223372036854775807(MB)'), memory_bytes=None, warnings=['limits_unparsed{memory_bytes}'])
    case('missing-data', page().split('<script')[0], failure='unrecognized', reason='markers')
    case('invalid-json', page().split('<script')[0] + '<script id=prob-data>{broken</script>', failure='unrecognized', reason='markers')
    case('duplicate-data', page() + '<script id=prob-data>{}</script>', failure='unrecognized', reason='markers')
    case('wrong-data-type', page(data={'background': '', 'input': '', 'output': '', 'ex': []}), failure='unrecognized', reason='markers')
    case('missing-data-key', page(data={'background': '', 'input': '', 'ex': EX}), failure='unrecognized', reason='markers')
    case('empty-ex', page(ex=''), pairs=[], warnings=['no_samples'])
    case('no-markers', page(ex='설명\n예시가 없습니다.\n 입력\nignored'), pairs=[], warnings=['no_samples'])
    for name, ex in [('output-first', '출력\n7'), ('double-input', '입력\n1\n입력\n2\n출력\n3'), ('dangling-input', '입력\n1')]:
        case(name, page(ex=ex), failure='parser_failure', reason='pairing')
    for n in [64, 65]:
        pairs = [(str(i) + '\n', str(i * 3) + '\n') for i in range(n)]
        ex = ''.join('입력\n' + a + '출력\n' + b for a, b in pairs)
        case(f'pairs-{n}', page(ex=ex), **({'pairs': pairs} if n == 64 else {'failure': 'parser_failure', 'reason': 'too_many_samples'}))
    private = '비공개 문제입니다. 대회에 속하지 않은 문제입니다.'
    private += ' ' * (71 - len(private.encode('utf-8')))
    assert len(private.encode('utf-8')) == 71
    case('auth-403', private, status=403, failure='auth_required')
    missing = '존재하지 않는 문제입니다\n'
    assert len(missing.encode('utf-8')) == 36
    case('not-found', missing, failure='not_found')
    case('unrecognized', '<p>잠시 기다려 주세요.</p>', failure='unrecognized', reason='markers')
    case('long-notice', missing + 'x' * 1024, failure='unrecognized', reason='markers')
    case('hidden-notice', '<p hidden>' + missing + '</p>', failure='unrecognized', reason='markers')
    case('notice-with-data-marker', missing + '<script id=prob-data>{}</script>', failure='unrecognized', reason='markers')
    case('challenge', '<div id=challenge-running></div>', failure='challenge')
    case('tolerance-hint', page(prose='The absolute error must be small.'), warnings=['tolerance_hint'])
    case('multiple-hint', page(prose='Print any valid solution.'), warnings=['multiple_answers_hint'])
    case('sample-not-prose', page(ex='입력\nabsolute error\n출력\nany valid solution'), pairs=[('absolute error\n', 'any valid solution\n')])
    case('login-redirect', '', status=302, headers=[['Location', '/index.php?mid=prob_page&act=dispMemberLoginForm']], failure='auth_required')
    case('other-id-redirect', '', status=302, headers=[['Location', '/prob_page?NO=2']], failure='unrecognized', reason='redirect')
    case('reordered-www', url='http://www.koistudy.net/prob_page?other=2&NO=1&x=3#samples')
    case('maximum-id', number='9999999', url='https://koistudy.net/prob_page?NO=9999999')
    for name, path in [('contest', '/comp/1'), ('competition', '/competition'), ('ksc', '/ksc2026'),
                       ('listing', '/problems'), ('collection', '/probCollection/1'), ('other', '/submit'),
                       ('missing-no', '/prob_page'), ('repeated-no', '/prob_page?NO=1&NO=1'),
                       ('zero', '/prob_page?NO=0'), ('leading-zero', '/prob_page?NO=01'),
                       ('long-id', '/prob_page?NO=10000000'), ('extra-slash', '/prob_page/?NO=1')]:
        case(name, url='https://koistudy.net' + path, wire=False, failure='unsupported', reason='url')


if __name__ == '__main__':
    main()
