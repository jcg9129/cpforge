"""Synthetic Dotcpp pages written from the adapter contract, never copied online."""
from pathlib import Path
from boj_fixtures import toml

ROOT = Path(__file__).resolve().parents[1] / 'tests/fixtures/sites/dotcpp'
URL = 'https://www.dotcpp.com/oj/problem1000.html'
PAIR = [('1 2\n3 4\n', '10\n')]


def samples(pairs):
    return ''.join('<div class=input><pre class=sampledata>' + a + '</pre></div>'
                   '<div class=output><pre class=sampledata>' + b + '</pre></div>' for a, b in pairs)


def page(*, title='合计', number='1000', time='1.25s', memory='128MB',
         sides=None, extra_limits='', sidebar='', prose='计算总和。'):
    limits = ''.join('<span class=tooltip-test title="Ignore per-language: 99s 999MB">' + label + value + '</span>'
                     for label, value in [('时间限制: ', time), ('内存限制: ', memory)] if value is not None)
    return ('<!doctype html><meta charset=utf-8><title>Unused title</title>'
            '<link rel=canonical href="https://www.dotcpp.com/oj/problem' + number + '.html"><main class=row_detail><div class=article-text>'
            '<div class=problem-heading><h1 class=subtitle>题目 ' + number + ': ' + title + '</h1>' + limits + extra_limits + '</div>'
            '<div class=panel_prob><h2 class=h_inherit>题目描述</h2><div class=panel_prob_body>' + prose + '</div></div>'
            '<div class=panel_prob><h2 class=h_inherit>输入格式</h2><div class=panel_prob_body>整数。</div></div>'
            '<div class=panel_prob><h2 class=h_inherit>输出格式</h2><div class=panel_prob_body>总和。</div></div>'
            '<div class=panel_prob><h2 class=h_inherit>提示</h2><div class=panel_prob_body>' +
            (samples([('1 2\r\n3 4', '10')]) if sides is None else sides) + '</div></div></div>' + sidebar + '</main>')


def case(name, raw=None, *, pairs=None, warnings=None, time_ms=1250, memory_bytes=134217728,
         title='合计', failure=None, reason='', url=URL, number='1000', wire=True, exchanges=None):
    directory = ROOT / name
    directory.mkdir(parents=True, exist_ok=True)
    canonical = f'https://www.dotcpp.com/oj/problem{number}.html'
    if failure:
        expect = {'failure': failure, 'reason': reason}
    else:
        pairs = PAIR if pairs is None else pairs
        assert len(set(pairs)) == len(pairs)
        expect = {'identity': 'dotcpp:' + number, 'url': canonical, 'kind': 'batch',
                  'limits': {k: v for k, v in [('time_ms', time_ms), ('memory_bytes', memory_bytes)] if v is not None},
                  'availability': {'title': title is not None, 'kind': True, 'time_ms': time_ms is not None, 'memory_bytes': memory_bytes is not None},
                  'warnings': warnings or [], 'samples': [{'input': a, 'answer': b} for a, b in pairs]}
        if title is not None:
            expect['title'] = title
    record = f'adapter = "dotcpp"\ninput = {toml(url)}\nselection = "problem"\nexpect = {toml(expect)}\n'
    if wire:
        exchanges = exchanges if exchanges is not None else [(canonical, 200, [], page(number=number) if raw is None else raw)]
        for i, (request, status, headers, body) in enumerate(exchanges):
            filename = f'body-{i}.html'
            (directory / filename).write_text(body, encoding='utf-8', newline='')
            exchange = {'url': request, 'conditional': False, 'status': status,
                        'headers': [['Content-Type', 'text/html; charset=utf-8']] + headers,
                        'body': filename, 'body_encoding': 'identity'}
            record += '\n[[exchange]]\n' + ''.join(f'{key} = {toml(value)}\n' for key, value in exchange.items())
    (directory / 'case.toml').write_text(record, encoding='utf-8', newline='\n')


def main():
    case('ordinary')
    case('two-pairs', page(sides=samples(PAIR + [('7 8', '15')])), pairs=PAIR + [('7 8\n', '15\n')])
    case('placeholder', page(sides=samples([('无', '42')])), pairs=[('无\n', '42\n')])
    case('bracket-title', page(title='[基础练习] 合计'), title='[基础练习] 合计')
    case('collapsed-title', page(title='  两个   数\n的总和  '), title='两个 数 的总和')
    case('empty-title', page(title=''), title=None, warnings=['title_unparsed'])
    case('long-title', page(title='题' * 342), title=None, warnings=['title_unparsed'])
    case('title-number-mismatch', page(number='1001'), failure='unrecognized', reason='markers')
    case('duplicate-title', page() + '<h1 class=subtitle>题目 1000: Other</h1>', failure='unrecognized', reason='markers')
    case('malformed-limits', page(time='1 秒', memory='128M'), time_ms=None, memory_bytes=None,
         warnings=['limits_unparsed{time_ms}', 'limits_unparsed{memory_bytes}'])
    case('missing-time', page(time=None), time_ms=None, warnings=['limits_unparsed{time_ms}'])
    case('missing-memory', page(memory=None), memory_bytes=None, warnings=['limits_unparsed{memory_bytes}'])
    for name, value in [('zero-time', '0s'), ('fractional-ms', '0.0005s'), ('overflow-time', '9223372036854775807s')]:
        case(name, page(time=value), time_ms=None, warnings=['limits_unparsed{time_ms}'])
    case('fast-time', page(time='0.025s'), time_ms=25)
    for name, value in [('zero-memory', '0MB'), ('overflow-memory', '9223372036854775807MB')]:
        case(name, page(memory=value), memory_bytes=None, warnings=['limits_unparsed{memory_bytes}'])
    for name, label in [('duplicate-time', '时间限制: 2s'), ('duplicate-memory', '内存限制: 1MB')]:
        case(name, page(extra_limits='<span class=tooltip-test>' + label + '</span>'), failure='unrecognized', reason='markers')
    case('unknown-id', '<div class=div_errorbox><h2>找不到这个问题!</h2></div>', failure='not_found')
    case('other-notice', '<div class=div_errorbox><h2>暂时无法访问</h2></div>', failure='unrecognized', reason='markers')
    case('missing-panel', page().replace('class=panel_prob>', 'class=other>'), failure='unrecognized', reason='markers')
    case('missing-body', page().replace('class=panel_prob_body>', 'class=other>'), failure='unrecognized', reason='markers')
    case('output-first', page(sides='<div class=output><pre class=sampledata>1</pre></div>'), failure='parser_failure', reason='pairing')
    case('input-only', page(sides='<div class=input><pre class=sampledata>1</pre></div>'), failure='parser_failure', reason='pairing')
    case('missing-pre', page(sides='<div class=input></div>'), failure='parser_failure', reason='pairing')
    case('duplicate-pre', page(sides='<div class=input><pre class=sampledata>1</pre><pre class=sampledata>2</pre></div>'), failure='parser_failure', reason='pairing')
    case('double-input', page(sides='<div class=input><pre class=sampledata>1</pre></div>' + samples([('2', '3')])), failure='parser_failure', reason='pairing')
    case('sidebar', page(sidebar='<aside><div class=output><pre class=sampledata>ignored</pre></div><span class=tooltip-test>时间限制: 99s</span></aside>'))
    case('no-samples', page(sides=''), pairs=[], warnings=['no_samples'])
    case('canonical-bytes', page(sides=samples([('a&lt;b&amp;c\r\n2', ' 3\t ')])), pairs=[('a<b&c\n2\n', ' 3\t \n')])
    for n in [64, 65]:
        pairs = [(str(i) + '\n', str(i * 2) + '\n') for i in range(n)]
        case(f'pairs-{n}', page(sides=samples(pairs)), **({'pairs': pairs} if n == 64 else {'failure': 'parser_failure', 'reason': 'too_many_samples'}))
    case('tolerance-hint', page(prose='The absolute error must be small.'), warnings=['tolerance_hint'])
    case('multiple-answer-hint', page(prose='Print any valid solution.'), warnings=['multiple_answers_hint'])
    case('challenge', '<div id=challenge-running></div>', failure='challenge')
    case('apex-input', url='http://DOTCPP.COM/oj/problem1000.html?ignored=1#sample')
    case('maximum-id', number='999999', url='https://dotcpp.com/oj/problem999999.html')
    for name, path, reason in [('contest', '/contest/42', 'contest_no_parser'), ('oj-contest', '/oj/contest42.html', 'contest_no_parser'),
                               ('status', '/oj/status.html', 'url'), ('problemstatus', '/oj/problemstatus1000.html', 'url'),
                               ('showsource', '/oj/showsource.php?id=1', 'url'), ('contestrank', '/contestrank/42', 'url'),
                               ('root-query', '/?x=1', 'url'), ('other', '/oj/submit.html?id=1000', 'url'),
                               ('short-id', '/oj/problem999.html', 'url'), ('long-id', '/oj/problem1000000.html', 'url'),
                               ('leading-zero', '/oj/problem01000.html', 'url'), ('extra-slash', '/oj/problem1000.html/', 'url')]:
        case(name, url='https://www.dotcpp.com' + path, wire=False, failure='unsupported', reason=reason)
    for name, target, failure, reason in [('login-redirect', '/user/login?next=problem', 'auth_required', ''),
                                          ('login-prefix', '/user/login/index', 'auth_required', ''),
                                          ('query-redirect', '/oj/problem1000.html?x=1', 'unrecognized', 'redirect'),
                                          ('other-problem-redirect', '/oj/problem1001.html', 'unrecognized', 'redirect')]:
        case(name, exchanges=[(URL, 302, [['Location', target]], '')], failure=failure, reason=reason)
    case('edge-cookie', exchanges=[(URL, 200, [['Set-Cookie', 'acw_tc=synthetic; Secure; HttpOnly']], page())])


if __name__ == '__main__':
    main()
